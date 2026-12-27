use actor_wasm_runtime::{
    ir_bin::{
        ABI_VERSION, Action, Actor, BinaryOp, CONC_DROP, CursorOptions, DataStore, ERR_BAD_MAGIC,
        ERR_INVALID_TAG, ERR_TRAILING_BYTES, ERR_TRUNCATED, EffectIntent, EventBinding, EventInput,
        EventPayload, Expr, FamilyOptions, FieldBinding, Function, Interaction, LIFE_ACTOR,
        MatchArm, MatchPattern, Node, OP_MUTATION, OP_QUERY, OP_STREAM, OperationSpec,
        POLICY_ACTIVATION, POLICY_INPUT_BINDING, POLICY_PREVENT_DEFAULT, POLICY_STOP_PROPAGATION,
        POLICY_SUBMIT, POLICY_TEXTKEYDOWN, PatchOp, Program, PropValue, Resource, ResponseFrame,
        Stmt, StyleParam, decode_deliver_tagged_response, decode_program, decode_response_frame,
        encode::{
            encode_deliver_error, encode_deliver_response, encode_deliver_tagged_response,
            encode_event_input, encode_program,
        },
    },
    runtime::Runtime,
    value::{ScalarSpec, Value, parse_json},
};

fn lit_str(s: &str) -> Expr {
    Expr::Literal(Value::Text(s.to_owned()))
}
fn lit_num(n: f64) -> Expr {
    Expr::Literal(Value::Num(n))
}
fn lit_bool(b: bool) -> Expr {
    Expr::Literal(Value::Bool(b))
}
fn local(name: &str) -> Expr {
    Expr::SrcLocal {
        name: name.to_owned(),
    }
}
fn state_expr(index: u32, name: &str) -> Expr {
    Expr::SrcState {
        scope: None,
        index,
        name: name.to_owned(),
    }
}

fn empty_actor(name: &str) -> Actor {
    Actor {
        name: name.to_owned(),
        reads: vec![],
        uses: vec![],
        state: vec![],
        scope_fields: vec![],
        derived: vec![],
        resources: vec![],
        resource_order: vec![],
        interactions: vec![],
        actions: vec![],
        view: vec![],
        headless: false,
        surfaces: vec![],
    }
}

fn load_and_mount(program: &Program) -> (Runtime, ResponseFrame) {
    let bytes = encode_program(program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).expect("set input");
    let loaded = rt.load_program_from_input(len);
    assert_eq!(loaded, program.actors.len() as i32);
    assert_eq!(rt.mount(), 0);
    let frame = decode_response_frame(rt.output()).expect("decode mount frame");
    (rt, frame)
}

fn dispatch(rt: &mut Runtime, event: EventInput) -> ResponseFrame {
    let (rc, frame) = dispatch_rc(rt, event);
    assert!(rc >= 0, "dispatch failed with rc={rc}");
    frame
}

fn dispatch_rc(rt: &mut Runtime, event: EventInput) -> (i32, ResponseFrame) {
    let bytes = encode_event_input(&event);
    let len = rt.set_input_bytes(&bytes).expect("set input");
    let rc = rt.dispatch_event_from_input(len);
    assert!(rc >= 0, "dispatch failed with rc={rc}");
    (
        rc,
        decode_response_frame(rt.output()).expect("decode event frame"),
    )
}

fn deliver_ok(rt: &mut Runtime, effect_id: u32, json: &str) -> ResponseFrame {
    let bytes = encode_deliver_response(effect_id, json);
    let len = rt.set_input_bytes(&bytes).expect("set input");
    assert_eq!(rt.deliver_response_from_input(len), 0);
    decode_response_frame(rt.output()).expect("decode deliver frame")
}

fn deliver_tagged(
    rt: &mut Runtime,
    effect_id: u32,
    variant: &str,
    raw_json: &str,
) -> ResponseFrame {
    let bytes = encode_deliver_tagged_response(effect_id, variant, raw_json);
    let len = rt.set_input_bytes(&bytes).expect("set input");
    assert_eq!(rt.deliver_tagged_response_from_input(len), 0);
    decode_response_frame(rt.output()).expect("decode tagged deliver frame")
}

fn deliver_err(rt: &mut Runtime, effect_id: u32, code: &str, msg: &str) -> ResponseFrame {
    let bytes = encode_deliver_error(effect_id, code, msg);
    let len = rt.set_input_bytes(&bytes).expect("set input");
    assert_eq!(rt.deliver_error_from_input(len), 0);
    decode_response_frame(rt.output()).expect("decode error frame")
}

#[test]
fn wir_roundtrip_and_malformed_rejection() {
    let mut actor = empty_actor("board");
    actor.state.push(("search".into(), Value::Text("".into())));
    actor.derived.push((
        "greeting".into(),
        Expr::Binary {
            op: BinaryOp::Add,
            lhs: Box::new(lit_str("hi ")),
            rhs: Box::new(state_expr(0, "search")),
        },
    ));
    let program = Program {
        value_profile: Default::default(),
        scalars: vec![
            (
                "SmallText".into(),
                ScalarSpec::Text {
                    max_utf8_bytes: 8000,
                    max_utf16_units: Some(2000),
                },
            ),
            (
                "Stage".into(),
                ScalarSpec::Enum {
                    values: vec!["new".into(), "meeting".into()],
                },
            ),
            ("Id".into(), ScalarSpec::Uuid),
            (
                "Money".into(),
                ScalarSpec::Decimal {
                    precision: 18,
                    scale: 2,
                },
            ),
        ],
        operations: vec![OperationSpec {
            name: "move".into(),
            kind: OP_MUTATION,
            invalidates: vec![(vec!["page".into()], Some("Saved".into()))],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![DataStore {
            name: "shared".into(),
            fields: vec![("count".into(), Value::Num(1.0))],
        }],
        functions: vec![Function {
            name: "double".into(),
            params: vec!["x".into()],
            body: Expr::Binary {
                op: BinaryOp::Mul,
                lhs: Box::new(local("x")),
                rhs: Box::new(lit_num(2.0)),
            },
        }],
        actors: vec![actor],
        style_params: vec![StyleParam {
            name: "--ui-pane-width".into(),
            unit: "px".into(),
            min: 100.0,
            max: 800.0,
        }],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let encoded = encode_program(&program);
    let decoded = decode_program(&encoded).expect("roundtrip decode");
    assert_eq!(decoded, program);

    // Malformed checks: never panic.
    assert_eq!(decode_program(b""), Err(ERR_TRUNCATED));
    assert_eq!(decode_program(b"NOPE\x01\x00\x00\x00"), Err(ERR_BAD_MAGIC));
    let mut trailing = encoded.clone();
    trailing.push(0xFF);
    assert_eq!(decode_program(&trailing), Err(ERR_TRAILING_BYTES));
    assert_eq!(
        decode_program(&encoded[..encoded.len() - 3]),
        Err(ERR_TRUNCATED)
    );

    let mut bad_tag = encode_event_input(&EventInput::DragDrop {
        source_node_id: 1,
        target_node_id: 2,
    });
    bad_tag[0] = 99;
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bad_tag).unwrap();
    assert_eq!(rt.dispatch_event_from_input(len), ERR_INVALID_TAG);
}

#[test]
fn scalar_normalization_and_json_roundtrip() {
    let stage = ScalarSpec::Enum {
        values: vec!["new".into(), "screening".into(), "customer".into()],
    };
    assert_eq!(stage.normalize("screening").as_deref(), Some("screening"));
    assert_eq!(stage.normalize("bogus"), None);

    let uuid = ScalarSpec::Uuid;
    assert_eq!(
        uuid.normalize("00000000-0000-4000-8000-0000000000AB")
            .as_deref(),
        Some("00000000-0000-4000-8000-0000000000ab")
    );
    assert_eq!(uuid.normalize("not-a-uuid"), None);

    let money = ScalarSpec::Decimal {
        precision: 18,
        scale: 2,
    };
    assert_eq!(money.normalize("1234.50").as_deref(), Some("1234.50"));
    assert_eq!(money.normalize("1234.5"), None);
    assert_eq!(money.checked_add("10.25", "4.75").as_deref(), Some("15.00"));

    let parsed =
        parse_json(r#"{"name":"Acme \"Pro\"","count":42,"ok":true,"nil":null,"arr":[1,2]}"#)
            .expect("parse json");
    assert_eq!(
        parsed.get_field("name"),
        Some(&Value::Text("Acme \"Pro\"".into()))
    );
    assert_eq!(parsed.get_field("count"), Some(&Value::Num(42.0)));
    assert_eq!(parsed.get_field("ok"), Some(&Value::Bool(true)));
    assert_eq!(parsed.get_field("nil"), Some(&Value::Null));
    let re = parse_json(&parsed.to_json_string()).expect("reparse");
    assert!(parsed.structural_eq(&re));
    assert!(parse_json("{bad").is_err());
}

#[test]
fn expressions_functions_transforms_fold_and_changes() {
    let mut actor = empty_actor("calc");
    actor.state.push((
        "rows".into(),
        Value::list(vec![
            Value::record(vec![
                ("id".into(), Value::Text("b".into())),
                ("n".into(), Value::Num(20.0)),
            ]),
            Value::record(vec![
                ("id".into(), Value::Text("a".into())),
                ("n".into(), Value::Num(10.0)),
            ]),
            Value::record(vec![
                ("id".into(), Value::Text("a".into())),
                ("n".into(), Value::Num(99.0)),
            ]),
        ]),
    ));
    // distinct_by(rows, r => r.id) |> sort_by(_, r => r.id) |> fold(0, (acc, r) => acc + add_one(r.n))
    let distinct = Expr::Transform {
        name: "distinct_by".into(),
        items: Box::new(state_expr(0, "rows")),
        binding: "r".into(),
        body: Box::new(Expr::Field {
            base: Box::new(local("r")),
            name: "id".into(),
        }),
    };
    let sorted = Expr::Transform {
        name: "sort_by".into(),
        items: Box::new(distinct),
        binding: "r".into(),
        body: Box::new(Expr::Field {
            base: Box::new(local("r")),
            name: "id".into(),
        }),
    };
    let sum_expr = Expr::Fold {
        items: Box::new(sorted),
        initial: Box::new(lit_num(0.0)),
        accumulator: "acc".into(),
        binding: "r".into(),
        body: Box::new(Expr::Binary {
            op: BinaryOp::Add,
            lhs: Box::new(local("acc")),
            rhs: Box::new(Expr::UserCall {
                name: "add_one".into(),
                args: vec![Expr::Field {
                    base: Box::new(local("r")),
                    name: "n".into(),
                }],
            }),
        }),
    };
    actor.derived.push(("total".into(), sum_expr));
    actor.derived.push((
        "patch_diff".into(),
        Expr::Call {
            name: "changes".into(),
            args: vec![
                Expr::Record(vec![
                    ("stage".into(), lit_str("new")),
                    ("owner".into(), lit_str("u1")),
                ]),
                Expr::Record(vec![
                    ("stage".into(), lit_str("meeting")),
                    ("owner".into(), lit_str("u1")),
                ]),
            ],
        },
    ));
    actor.view.push(Node::Element {
        tag: "p".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![Node::Text {
            value: Expr::Call {
                name: "text".into(),
                args: vec![Expr::Derived {
                    index: 0,
                    name: "total".into(),
                }],
            },
        }],
    });
    actor.view.push(Node::Element {
        tag: "span".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![Node::Text {
            value: Expr::Field {
                base: Box::new(Expr::Derived {
                    index: 1,
                    name: "patch_diff".into(),
                }),
                name: "stage".into(),
            },
        }],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![Function {
            name: "add_one".into(),
            params: vec!["x".into()],
            body: Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(local("x")),
                rhs: Box::new(lit_num(1.0)),
            },
        }],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (_rt, frame) = load_and_mount(&program);
    let texts: Vec<&str> = frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::CreateText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    // distinct keeps (b:20) and first (a:10) -> (10+1) + (20+1) = 32
    assert_eq!(texts, vec!["32", "meeting"]);
}

#[test]
fn resumable_await_continuation_and_concurrency_drop() {
    let mut actor = empty_actor("board");
    actor
        .state
        .push(("status".into(), Value::Text("idle".into())));
    actor.state.push(("epoch".into(), Value::Num(0.0)));
    actor.actions.push(Action {
        name: "relocate".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["to".into()],
        body: vec![
            Stmt::Set {
                scope: None,
                path: vec!["status".into()],
                value: lit_str("saving"),
            },
            Stmt::Await {
                settled: true,
                effect: OP_MUTATION,
                name: Some("res".into()),
                operation: "move".into(),
                argument: Expr::Record(vec![("stage".into(), local("to"))]),
            },
            Stmt::Match {
                is_option: false,
                value: local("res"),
                arms: vec![
                    MatchArm {
                        pattern: MatchPattern::Named("Returned".into()),
                        binding: Some("receipt".into()),
                        body: vec![Stmt::Match {
                            is_option: false,
                            value: local("receipt"),
                            arms: vec![
                                MatchArm {
                                    pattern: MatchPattern::Named("Saved".into()),
                                    binding: Some("ok".into()),
                                    body: vec![
                                        Stmt::Set {
                                            scope: None,
                                            path: vec!["status".into()],
                                            value: Expr::Binary {
                                                op: BinaryOp::Add,
                                                lhs: Box::new(lit_str("saved:")),
                                                rhs: Box::new(Expr::Field {
                                                    base: Box::new(local("ok")),
                                                    name: "id".into(),
                                                }),
                                            },
                                        },
                                        Stmt::Update {
                                            scope: None,
                                            path: vec!["epoch".into()],
                                            binding: "e".into(),
                                            current: state_expr(1, "epoch"),
                                            value: Expr::Binary {
                                                op: BinaryOp::Add,
                                                lhs: Box::new(local("e")),
                                                rhs: Box::new(lit_num(1.0)),
                                            },
                                        },
                                    ],
                                },
                                MatchArm {
                                    pattern: MatchPattern::Default,
                                    binding: None,
                                    body: vec![Stmt::Set {
                                        scope: None,
                                        path: vec!["status".into()],
                                        value: lit_str("refused"),
                                    }],
                                },
                            ],
                        }],
                    },
                    MatchArm {
                        pattern: MatchPattern::Named("Failed".into()),
                        binding: Some("err".into()),
                        body: vec![Stmt::Set {
                            scope: None,
                            path: vec!["status".into()],
                            value: Expr::Binary {
                                op: BinaryOp::Add,
                                lhs: Box::new(lit_str("failed:")),
                                rhs: Box::new(Expr::Field {
                                    base: Box::new(local("err")),
                                    name: "code".into(),
                                }),
                            },
                        }],
                    },
                    MatchArm {
                        pattern: MatchPattern::Default,
                        binding: None,
                        body: vec![Stmt::Set {
                            scope: None,
                            path: vec!["status".into()],
                            value: lit_str("other"),
                        }],
                    },
                ],
            },
        ],
    });
    actor.view.push(Node::Element {
        tag: "button".into(),
        attributes: vec![],
        binding: None,
        events: vec![(
            "click".into(),
            EventBinding {
                action: "relocate".into(),
                arguments: vec![lit_str("meeting")],
                policy: Some((lit_bool(true), lit_bool(true))),
                activation: None,
            },
        )],
        dynamic: vec![(
            "disabled".into(),
            Expr::SrcAction {
                name: "relocate".into(),
                member: "pending".into(),
            },
        )],
        children: vec![Node::Text {
            value: state_expr(0, "status"),
        }],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount_frame) = load_and_mount(&program);
    let (listener_id, policy_flags) = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener {
                listener_id,
                policy_flags,
                ..
            } => Some((*listener_id, *policy_flags)),
            _ => None,
        })
        .expect("button listener");
    assert_eq!(
        policy_flags,
        POLICY_PREVENT_DEFAULT | POLICY_STOP_PROPAGATION
    );

    // Click triggers relocate -> suspends at Await, emits Fetch, disables button!
    let click_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id,
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert_eq!(click_frame.effects.len(), 1);
    let effect_id = match &click_frame.effects[0] {
        EffectIntent::Fetch {
            effect_id,
            operation,
            body_json,
            ..
        } => {
            assert_eq!(operation, "move");
            assert_eq!(body_json, r#"{"stage":"meeting"}"#);
            *effect_id
        }
        other => panic!("expected fetch, got {other:?}"),
    };
    assert!(
        click_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "saving"))
    );
    assert!(click_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetProp {
            prop: PropValue::Disabled(true),
            ..
        }
    )));

    // Second click while pending is dropped by CONC_DROP!
    let dropped_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id,
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert!(dropped_frame.effects.is_empty());

    // Deliver Saved response -> resumes continuation!
    let resumed = deliver_ok(&mut rt, effect_id, r#"{"tag":"Saved","value":{"id":"c1"}}"#);
    assert!(
        resumed
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "saved:c1"))
    );
    assert!(resumed.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetProp {
            prop: PropValue::Disabled(false),
            ..
        }
    )));

    // Trigger again and deliver Failed error -> tests error arm!
    let click2 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let eff2 = match &click2.effects[0] {
        EffectIntent::Fetch { effect_id, .. } => *effect_id,
        _ => panic!("expected fetch"),
    };
    let err_frame = deliver_err(&mut rt, eff2, "denied", "blocked by broker");
    assert!(
        err_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "failed:denied"))
    );
}

#[test]
fn resource_family_cursor_append_parent_when_and_invalidate() {
    let mut actor = empty_actor("crm");
    actor.state.push((
        "stages".into(),
        Value::list(vec![Value::Text("new".into()), Value::Text("won".into())]),
    ));
    actor.resources.push(Resource {
        name: "columns".into(),
        operation: "page".into(),
        op_kind: OP_QUERY,
        query: Some("PageQuery".into()),
        argument: Expr::Transform {
            name: "map".into(),
            items: Box::new(state_expr(0, "stages")),
            binding: "s".into(),
            body: Box::new(Expr::Record(vec![
                ("stage".into(), local("s")),
                ("cursor".into(), Expr::Literal(Value::Null)),
            ])),
        },
        when: None,
        watch: None,
        ready: None,
        family: Some(FamilyOptions {
            key: "stage".into(),
            max_instances: 6,
        }),
        cursor: Some(CursorOptions {
            revision: None,
            input: "cursor".into(),
            items: "items".into(),
            key: "id".into(),
            next: "next".into(),
            more: "more".into(),
            max_pages: 5,
            max_items: 20,
            max_bytes: 65536,
        }),
        cache: None,
        data_parents: vec![],
    });
    // Dependent resource gated on columns being ready.
    actor.resources.push(Resource {
        name: "summary".into(),
        operation: "sum_op".into(),
        op_kind: OP_QUERY,
        query: None,
        argument: Expr::Record(vec![("all".into(), lit_bool(true))]),
        when: Some(Expr::Binary {
            op: BinaryOp::Eq,
            lhs: Box::new(Expr::SrcResource {
                name: "columns".into(),
                member: "status".into(),
            }),
            rhs: Box::new(lit_str("ready")),
        }),
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec!["columns".into()],
    });
    actor.resource_order = vec!["columns".into(), "summary".into()];
    actor.actions.push(Action {
        name: "load_more".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["stage".into()],
        body: vec![Stmt::ResourceCommand {
            command: "append".into(),
            name: "columns".into(),
            key: Some(local("stage")),
        }],
    });
    actor.actions.push(Action {
        name: "reconcile".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Invalidate {
            query: "PageQuery".into(),
            input: "inp".into(),
            result: "res".into(),
            predicate: Expr::Binary {
                op: BinaryOp::Eq,
                lhs: Box::new(Expr::Field {
                    base: Box::new(local("inp")),
                    name: "stage".into(),
                }),
                rhs: Box::new(lit_str("new")),
            },
            targets: vec![],
        }],
    });
    actor.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![
            Node::Each {
                items: Expr::SrcResource {
                    name: "columns".into(),
                    member: "entries".into(),
                },
                name: "entry".into(),
                key: Expr::Field {
                    base: Box::new(local("entry")),
                    name: "key".into(),
                },
                children: vec![Node::Element {
                    tag: "section".into(),
                    attributes: vec![],
                    binding: None,
                    events: vec![(
                        "click".into(),
                        EventBinding {
                            action: "load_more".into(),
                            arguments: vec![Expr::Field {
                                base: Box::new(local("entry")),
                                name: "key".into(),
                            }],
                            policy: None,
                            activation: None,
                        },
                    )],
                    dynamic: vec![],
                    children: vec![Node::Text {
                        value: Expr::Call {
                            name: "text".into(),
                            args: vec![Expr::Length(Box::new(Expr::Field {
                                base: Box::new(Expr::Call {
                                    name: "value_or".into(),
                                    args: vec![
                                        Expr::Field {
                                            base: Box::new(local("entry")),
                                            name: "data".into(),
                                        },
                                        Expr::Record(vec![("items".into(), Expr::List(vec![]))]),
                                    ],
                                }),
                                name: "items".into(),
                            }))],
                        },
                    }],
                }],
            },
            Node::Element {
                tag: "button".into(),
                attributes: vec![],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "reconcile".into(),
                        arguments: vec![],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![],
                children: vec![Node::Text {
                    value: lit_str("Reconcile"),
                }],
            },
        ],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount_frame) = load_and_mount(&program);
    // Mount should emit 2 family fetches ("new" and "won"), NOT "summary" yet.
    assert_eq!(mount_frame.effects.len(), 2);
    let (eff_new, eff_won) = match (&mount_frame.effects[0], &mount_frame.effects[1]) {
        (EffectIntent::Fetch { effect_id: a, .. }, EffectIntent::Fetch { effect_id: b, .. }) => {
            (*a, *b)
        }
        _ => panic!("expected 2 fetches"),
    };

    // Deliver page 1 for "new" (has_more=true) and "won" (has_more=false).
    let f1 = deliver_ok(
        &mut rt,
        eff_new,
        r#"{"items":[{"id":"1"}],"next":"cur2","more":true}"#,
    );
    assert!(f1.effects.is_empty()); // "won" still loading so "summary" waits!

    let f2 = deliver_ok(
        &mut rt,
        eff_won,
        r#"{"items":[{"id":"w1"}],"next":null,"more":false}"#,
    );
    // Now both columns are ready -> dependent "summary" fires automatically!
    assert_eq!(f2.effects.len(), 1);
    let summary_eff = match &f2.effects[0] {
        EffectIntent::Fetch {
            effect_id,
            operation,
            ..
        } if operation == "sum_op" => *effect_id,
        other => panic!("expected sum_op fetch, got {other:?}"),
    };

    // Find listeners: first 2 are section clicks ("new", "won"), 3rd is button ("reconcile").
    let listeners: Vec<u32> = mount_frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::SetEventListener { listener_id, .. } => Some(*listener_id),
            _ => None,
        })
        .collect();
    assert_eq!(listeners.len(), 3);

    // Click "new" section -> triggers `append columns("new")` with cursor="cur2"
    // AND cancels in-flight "summary" because columns.status transitioned to "loading"!
    let app_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: listeners[0],
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert_eq!(app_frame.effects.len(), 2);
    assert!(
        app_frame
            .effects
            .iter()
            .any(|e| matches!(e, EffectIntent::Cancel { effect_id } if *effect_id == summary_eff))
    );
    let eff_page2 = app_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                body_json,
                ..
            } if body_json.contains(r#""cursor":"cur2""#) => Some(*effect_id),
            _ => None,
        })
        .expect("expected append fetch with cur2");

    // Deliver page 2 (including duplicate id "1" and new id "2") -> merges cleanly to 2 items!
    let merged_frame = deliver_ok(
        &mut rt,
        eff_page2,
        r#"{"items":[{"id":"1"},{"id":"2"}],"next":null,"more":false}"#,
    );
    assert!(
        merged_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "2"))
    );

    // Click reconcile button -> invalidates ONLY "new" stage (plus cancels re-started summary)!
    let inv_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: listeners[2],
            payload: EventPayload::None { mods: 0 },
        },
    );
    let inv_fetches: Vec<&EffectIntent> = inv_frame
        .effects
        .iter()
        .filter(|e| matches!(e, EffectIntent::Fetch { .. }))
        .collect();
    assert_eq!(inv_fetches.len(), 1);
    assert!(matches!(
        inv_fetches[0],
        EffectIntent::Fetch { body_json, .. } if body_json.contains(r#""stage":"new""#)
    ));
}

#[test]
fn keyed_each_reorder_bind_value_scope_emit_and_drag_drop() {
    let mut actor = empty_actor("ui");
    actor.state.push(("search".into(), Value::Text("a".into())));
    actor.state.push((
        "items".into(),
        Value::list(vec![
            Value::Text("k1".into()),
            Value::Text("k2".into()),
            Value::Text("k3".into()),
        ]),
    ));
    actor
        .state
        .push(("moved".into(), Value::Text("none".into())));

    actor.interactions.push(Interaction {
        name: "movement".into(),
        action: "do_move".into(),
        accept: Expr::Binary {
            op: BinaryOp::Neq,
            lhs: Box::new(local("$dragSource")),
            rhs: Box::new(local("$dragTarget")),
        },
    });
    actor.actions.push(Action {
        name: "reverse_items".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["items".into()],
            value: Expr::Call {
                name: "reverse".into(),
                args: vec![state_expr(1, "items")],
            },
        }],
    });
    actor.actions.push(Action {
        name: "do_move".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["src".into(), "dst".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["moved".into()],
            value: Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(local("src")),
                    rhs: Box::new(lit_str("->")),
                }),
                rhs: Box::new(local("dst")),
            },
        }],
    });
    // Component-style emit action.
    actor.actions.push(Action {
        name: "child_click".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Emit {
            binding: "$out".into(),
            target: Some("reverse_items".into()),
            argument: lit_bool(true),
            arguments: vec![],
        }],
    });

    actor.view.push(Node::Element {
        tag: "form".into(),
        attributes: vec![],
        binding: None,
        events: vec![(
            "submit".into(),
            EventBinding {
                action: "child_click".into(),
                arguments: vec![],
                policy: None,
                activation: None,
            },
        )],
        dynamic: vec![],
        children: vec![
            Node::Element {
                tag: "input".into(),
                attributes: vec![],
                binding: Some(FieldBinding {
                    property: "value".into(),
                    path: vec!["search".into()],
                    value: state_expr(0, "search"),
                }),
                events: vec![],
                dynamic: vec![],
                children: vec![],
            },
            Node::Each {
                items: state_expr(1, "items"),
                name: "k".into(),
                key: local("k"),
                children: vec![Node::Element {
                    tag: "li".into(),
                    attributes: vec![("drag:source".into(), "movement".into())],
                    binding: None,
                    events: vec![],
                    dynamic: vec![
                        ("drag:key".into(), local("k")),
                        ("drag:value".into(), local("k")),
                    ],
                    children: vec![Node::Text { value: local("k") }],
                }],
            },
            Node::Element {
                tag: "section".into(),
                attributes: vec![("drag:target".into(), "movement".into())],
                binding: None,
                events: vec![],
                dynamic: vec![
                    ("drag:key".into(), lit_str("dest")),
                    ("drag:value".into(), lit_str("dest")),
                ],
                children: vec![Node::Text {
                    value: state_expr(2, "moved"),
                }],
            },
        ],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount_frame) = load_and_mount(&program);

    // Verify submit listener has POLICY_SUBMIT | POLICY_PREVENT_DEFAULT, input has POLICY_INPUT_BINDING.
    let mut submit_lid = 0;
    let mut input_lid = 0;
    let mut li_nodes = Vec::new();
    let mut section_node = 0;
    for p in &mount_frame.patches {
        match p {
            PatchOp::SetEventListener {
                event_name,
                listener_id,
                policy_flags,
                ..
            } => {
                if event_name == "submit" {
                    assert_eq!(*policy_flags, POLICY_SUBMIT | POLICY_PREVENT_DEFAULT);
                    submit_lid = *listener_id;
                } else if event_name == "input" {
                    assert_eq!(*policy_flags, POLICY_INPUT_BINDING);
                    input_lid = *listener_id;
                }
            }
            PatchOp::CreateElement { node_id, tag, .. } => {
                if tag == "li" {
                    li_nodes.push(*node_id);
                } else if tag == "section" {
                    section_node = *node_id;
                }
            }
            _ => {}
        }
    }
    assert_eq!(li_nodes.len(), 3);
    assert_ne!(section_node, 0);

    // Typing into bind:value input emits ONLY SetProp(Value), zero CreateElement/RemoveNode!
    let type_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: input_lid,
            payload: EventPayload::Input {
                value: "ab".into(),
                checked: false,
                number: None,
            },
        },
    );
    assert!(type_frame.patches.iter().all(|p| !matches!(
        p,
        PatchOp::CreateElement { .. } | PatchOp::RemoveNode { .. }
    )));
    assert!(type_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetProp {
            prop: PropValue::Value(v),
            ..
        } if v == "ab"
    )));

    // Submitting form fires child_click -> Emit -> reverse_items!
    // Keyed Each MUST reorder existing <li> nodes with InsertChild and ZERO CreateElement/RemoveNode!
    let rev_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: submit_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert!(rev_frame.patches.iter().all(|p| !matches!(
        p,
        PatchOp::CreateElement { .. } | PatchOp::RemoveNode { .. }
    )));
    assert!(
        rev_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::InsertChild { .. }))
    );

    // DragDrop from first <li> ("k1") to <section> ("dest") executes movement -> do_move!
    let drop_frame = dispatch(
        &mut rt,
        EventInput::DragDrop {
            source_node_id: li_nodes[0],
            target_node_id: section_node,
        },
    );
    assert!(
        drop_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "k1->dest"))
    );
}

#[test]
fn for_loop_with_await_and_scoped_component_references() {
    let mut actor = empty_actor("batch");
    actor.state.push(("done".into(), Value::Num(0.0)));
    actor
        .scope_fields
        .push((7, vec![("local_count".into(), Value::Num(10.0))]));
    actor.actions.push(Action {
        name: "run_batch".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::For {
            binding: "id".into(),
            items: Expr::List(vec![lit_str("a"), lit_str("b")]),
            limit: 10,
            body: vec![
                Stmt::Await {
                    settled: true,
                    effect: OP_MUTATION,
                    name: Some("r".into()),
                    operation: "del".into(),
                    argument: Expr::Record(vec![("id".into(), local("id"))]),
                },
                Stmt::Update {
                    scope: None,
                    path: vec!["done".into()],
                    binding: "d".into(),
                    current: state_expr(0, "done"),
                    value: Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: Box::new(local("d")),
                        rhs: Box::new(lit_num(1.0)),
                    },
                },
            ],
        }],
    });
    actor.actions.push(Action {
        name: "inc_scope".into(),
        scope: Some(7),
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["$scope7".into()],
        body: vec![Stmt::Set {
            scope: Some(7),
            path: vec!["local_count".into()],
            value: Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(Expr::SrcState {
                    scope: Some(7),
                    index: 0,
                    name: "local_count".into(),
                }),
                rhs: Box::new(lit_num(1.0)),
            },
        }],
    });
    actor.view.push(Node::Scope {
        name: "Panel".into(),
        instance: 7,
        reference_aliases: vec![],
        children: vec![
            Node::Element {
                tag: "button".into(),
                attributes: vec![],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "inc_scope".into(),
                        arguments: vec![local("$scope7")],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![(
                    "aria-controls".into(),
                    Expr::Reference {
                        owner: None,
                        declaration: 0,
                        key: None,
                    },
                )],
                children: vec![Node::Text {
                    value: Expr::Call {
                        name: "text".into(),
                        args: vec![Expr::SrcState {
                            scope: Some(7),
                            index: 0,
                            name: "local_count".into(),
                        }],
                    },
                }],
            },
            Node::Element {
                tag: "div".into(),
                attributes: vec![],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "run_batch".into(),
                        arguments: vec![],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![(
                    "ref".into(),
                    Expr::Reference {
                        owner: None,
                        declaration: 0,
                        key: None,
                    },
                )],
                children: vec![Node::Text {
                    value: Expr::Call {
                        name: "text".into(),
                        args: vec![state_expr(0, "done")],
                    },
                }],
            },
        ],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount_frame) = load_and_mount(&program);

    // Verify aria-controls matches the referenced div's deterministic `id`!
    let aria_controls = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetAttr { name, value, .. } if name == "aria-controls" => Some(value.clone()),
            _ => None,
        })
        .expect("aria-controls attr");
    let ref_id = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetAttr { name, value, .. } if name == "id" => Some(value.clone()),
            _ => None,
        })
        .expect("id attr");
    assert_eq!(aria_controls, ref_id);

    let listeners: Vec<u32> = mount_frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::SetEventListener { listener_id, .. } => Some(*listener_id),
            _ => None,
        })
        .collect();
    assert_eq!(listeners.len(), 2);

    // Click scoped button -> increments scope_state local_count 10 -> 11!
    let sc = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: listeners[0],
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert!(
        sc.patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "11"))
    );

    // Click batch div -> For loop executes 2 sequential Awaits!
    let b1 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: listeners[1],
            payload: EventPayload::None { mods: 0 },
        },
    );
    let eff_a = match &b1.effects[0] {
        EffectIntent::Fetch {
            effect_id,
            body_json,
            ..
        } => {
            assert_eq!(body_json, r#"{"id":"a"}"#);
            *effect_id
        }
        _ => panic!("expected first loop fetch"),
    };
    let b2 = deliver_ok(&mut rt, eff_a, r#"{"tag":"Saved","value":{}}"#);
    assert!(
        b2.patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "1"))
    );
    let eff_b = match &b2.effects[0] {
        EffectIntent::Fetch {
            effect_id,
            body_json,
            ..
        } => {
            assert_eq!(body_json, r#"{"id":"b"}"#);
            *effect_id
        }
        _ => panic!("expected second loop fetch"),
    };
    let b3 = deliver_ok(&mut rt, eff_b, r#"{"tag":"Saved","value":{}}"#);
    assert!(b3.effects.is_empty());
    assert!(
        b3.patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "2"))
    );
}

#[test]
fn c_abi_exports_smoke() {
    assert_eq!(actor_wasm_runtime::actor_abi_version(), ABI_VERSION);
    let actor = empty_actor("hello");
    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let bytes = encode_program(&program);
    let ptr = actor_wasm_runtime::actor_input_ptr(bytes.len() as u32);
    assert_ne!(ptr, 0);
    // Write via safe Runtime test path isn't needed for smoke; test dispose cleanly.
    assert_eq!(actor_wasm_runtime::actor_dispose(), 0);
}

#[test]
fn multi_actor_shared_store_cross_actor_invalidation_and_persistent_streams() {
    // Actor 0 ("shell") watches a persistent `location` stream, writes `workspace.theme` via Invoke,
    // and renders a `route:navigate` anchor.
    let mut shell = empty_actor("shell");
    shell.reads.push("workspace".into());
    shell.uses.push("set_theme".into());
    shell.resources.push(Resource {
        name: "current_route".into(),
        operation: "location".into(),
        op_kind: OP_STREAM,
        query: None,
        argument: Expr::Record(vec![]),
        when: None,
        watch: None,
        ready: Some("on_route".into()),
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    shell.state.push(("seen_routes".into(), Value::Num(0.0)));
    shell.actions.push(Action {
        name: "on_route".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["loc".into()],
        body: vec![
            Stmt::Update {
                scope: None,
                path: vec!["seen_routes".into()],
                binding: "n".into(),
                current: state_expr(0, "seen_routes"),
                value: Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(local("n")),
                    rhs: Box::new(lit_num(1.0)),
                },
            },
            Stmt::Invoke {
                capability: "set_theme".into(),
                store: "workspace".into(),
                field: "theme".into(),
                argument: Expr::Field {
                    base: Box::new(local("loc")),
                    name: "route".into(),
                },
            },
        ],
    });
    shell.actions.push(Action {
        name: "invalidate_companies".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Invalidate {
            query: "list_companies".into(),
            input: "inp".into(),
            result: "res".into(),
            predicate: lit_bool(true),
            targets: vec![],
        }],
    });
    shell.view.push(Node::Element {
        tag: "a".into(),
        attributes: vec![],
        binding: None,
        events: vec![(
            "click".into(),
            EventBinding {
                action: "invalidate_companies".into(),
                arguments: vec![],
                policy: None,
                activation: None,
            },
        )],
        dynamic: vec![(
            "route:navigate".into(),
            Expr::Record(vec![("tag".into(), lit_str("Companies"))]),
        )],
        children: vec![Node::Text {
            value: Expr::Call {
                name: "text".into(),
                args: vec![state_expr(0, "seen_routes")],
            },
        }],
    });

    // Actor 1 ("company") reads `workspace.theme` and queries `list_companies`.
    let mut company = empty_actor("company");
    company.reads.push("workspace".into());
    company.resources.push(Resource {
        name: "rows".into(),
        operation: "list_companies".into(),
        op_kind: OP_QUERY,
        query: Some("list_companies".into()),
        argument: Expr::Record(vec![]),
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    company.view.push(Node::Element {
        tag: "p".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![Node::Text {
            value: Expr::SrcData {
                store: "workspace".into(),
                field: "theme".into(),
            },
        }],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![DataStore {
            name: "workspace".into(),
            fields: vec![("theme".into(), Value::Text("light".into()))],
        }],
        functions: vec![],
        actors: vec![shell, company],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![("set_theme".into(), "workspace".into(), "theme".into())],
        store_field_types: vec![],
    };

    let (mut rt, mount_frame) = load_and_mount(&program);
    // Verify route:navigate emits data-route-op + POLICY_PREVENT_DEFAULT on click!
    assert!(mount_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "data-route-op" && value == "navigate"
    )));
    let click_lid = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener {
                event_name,
                listener_id,
                policy_flags,
                ..
            } if event_name == "click" => {
                assert_ne!(policy_flags & POLICY_PREVENT_DEFAULT, 0);
                Some(*listener_id)
            }
            _ => None,
        })
        .expect("route anchor click listener");

    // Mount emits both stream `location` (actor 0) and query `list_companies` (actor 1).
    let loc_eff = mount_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                op_kind,
                operation,
                ..
            } if operation == "location" && *op_kind == OP_STREAM => Some(*effect_id),
            _ => None,
        })
        .expect("stream location effect");
    let comp_eff = mount_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                operation,
                ..
            } if operation == "list_companies" => Some(*effect_id),
            _ => None,
        })
        .expect("company query effect");
    let _ = deliver_ok(&mut rt, comp_eff, r#"{"items":[]}"#);

    // First stream emission updates shell `seen_routes` -> 1 AND writes shared `workspace.theme` -> "companies" visible in company actor!
    let r1 = deliver_ok(&mut rt, loc_eff, r#"{"route":"companies"}"#);
    assert!(
        r1.patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "companies"))
    );

    // Second stream emission on the SAME `loc_eff` MUST still be delivered (persistent stream)!
    let r2 = deliver_ok(&mut rt, loc_eff, r#"{"route":"people"}"#);
    assert!(
        r2.patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "2"))
    );
    assert!(
        r2.patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "people"))
    );

    // B07 isolation: Stmt::Invalidate from shell actor MUST NOT invalidate company actor's `list_companies`!
    let inv = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: click_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert!(!inv.effects.iter().any(|e| matches!(
        e,
        EffectIntent::Fetch {
            actor_idx: 1,
            operation,
            ..
        } if operation == "list_companies"
    )));
}

#[test]
fn host_view_canvas_points_sync_diff_and_json_event_dispatch() {
    let mut actor = empty_actor("map");
    actor
        .state
        .push(("selected".into(), Value::Text("nyc".into())));
    actor.actions.push(Action {
        name: "pick".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["id".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["selected".into()],
            value: local("id"),
        }],
    });
    actor.view.push(Node::Host {
        operation: "canvas_points".into(),
        argument: Expr::Record(vec![
            (
                "points".into(),
                Expr::List(vec![Expr::Record(vec![
                    ("id".into(), lit_str("nyc")),
                    ("label".into(), lit_str("New York")),
                    ("x".into(), lit_num(25.0)),
                    ("y".into(), lit_num(40.0)),
                ])]),
            ),
            ("selected".into(), state_expr(0, "selected")),
        ]),
        event: Box::new(EventBinding {
            action: "pick".into(),
            arguments: vec![Expr::Field {
                base: Box::new(Expr::SrcInteraction {
                    event: "host:canvas_points".into(),
                }),
                name: "id".into(),
            }],
            policy: None,
            activation: None,
        }),
        reference: None,
        attributes: vec![("class".into(), "map-stage".into())],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount_frame) = load_and_mount(&program);
    let (host_lid, initial_json) = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SyncHost {
                operation,
                listener_id,
                arg_json,
                ..
            } if operation == "canvas_points" => Some((*listener_id, arg_json.clone())),
            _ => None,
        })
        .expect("SyncHost patch on mount");
    assert!(initial_json.contains(r#""selected":"nyc""#));

    // Dispatch canvas_points selection event via EventPayload::Json!
    let pick_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: host_lid,
            payload: EventPayload::Json {
                json: r#"{"id":"sfo"}"#.into(),
            },
        },
    );
    assert!(pick_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SyncHost {
            operation,
            listener_id,
            arg_json,
            ..
        } if operation == "canvas_points" && *listener_id == host_lid && arg_json.contains(r#""selected":"sfo""#)
    )));

    // Re-selecting the same point produces NO redundant SyncHost patch!
    let noop_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: host_lid,
            payload: EventPayload::Json {
                json: r#"{"id":"sfo"}"#.into(),
            },
        },
    );
    assert!(
        !noop_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SyncHost { .. }))
    );
}

#[test]
fn dynamic_textkeydown_policy_observe_loop_and_ref_alias_resolution() {
    let mut actor = empty_actor("combobox");
    actor.state.push(("query".into(), Value::Text("".into())));
    actor.state.push(("observed".into(), Value::Num(0.0)));
    actor.state.push(("last_ts".into(), Value::Num(0.0)));
    actor.actions.push(Action {
        name: "reconcile".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["q".into()],
        body: vec![Stmt::Update {
            scope: None,
            path: vec!["observed".into()],
            binding: "n".into(),
            current: state_expr(1, "observed"),
            value: Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(local("n")),
                rhs: Box::new(lit_num(1.0)),
            },
        }],
    });
    actor.actions.push(Action {
        name: "on_key".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["k".into(), "val".into(), "ts".into()],
        body: vec![
            Stmt::Set {
                scope: None,
                path: vec!["query".into()],
                value: Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(local("k")),
                    rhs: Box::new(local("val")),
                },
            },
            Stmt::Set {
                scope: None,
                path: vec!["last_ts".into()],
                value: local("ts"),
            },
            Stmt::Await {
                settled: false,
                effect: OP_MUTATION,
                name: None,
                operation: "focus_input".into(),
                argument: Expr::Record(vec![
                    (
                        "target".into(),
                        Expr::Reference {
                            owner: None,
                            declaration: 99,
                            key: None,
                        },
                    ),
                    ("prevent_scroll".into(), lit_bool(true)),
                ]),
            },
        ],
    });
    // Scope aliases consumer ref (decl 99) -> exported child ref (decl 0 inside scope 3).
    actor.view.push(Node::Scope {
        name: "Combo".into(),
        instance: 3,
        reference_aliases: vec![(
            Expr::Reference {
                owner: None,
                declaration: 99,
                key: None,
            },
            Expr::Reference {
                owner: Some(Box::new(local("$scope3"))),
                declaration: 0,
                key: None,
            },
        )],
        children: vec![Node::Element {
            tag: "div".into(),
            attributes: vec![("focus-on-mount".into(), "true".into())],
            binding: None,
            events: vec![(
                "observe".into(),
                EventBinding {
                    action: "reconcile".into(),
                    arguments: vec![state_expr(0, "query")],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![
                ("style:--ui-pane-width".into(), lit_num(280.0)),
                (
                    "aria-controls".into(),
                    Expr::Reference {
                        owner: None,
                        declaration: 99,
                        key: None,
                    },
                ),
            ],
            children: vec![Node::Element {
                tag: "input".into(),
                attributes: vec![],
                binding: None,
                events: vec![(
                    "textkeydown".into(),
                    EventBinding {
                        action: "on_key".into(),
                        arguments: vec![
                            Expr::Field {
                                base: Box::new(Expr::Field {
                                    base: Box::new(Expr::SrcInteraction {
                                        event: "textkeydown".into(),
                                    }),
                                    name: "key".into(),
                                }),
                                name: "key".into(),
                            },
                            Expr::Field {
                                base: Box::new(Expr::SrcInteraction {
                                    event: "textkeydown".into(),
                                }),
                                name: "value".into(),
                            },
                            Expr::Field {
                                base: Box::new(Expr::Field {
                                    base: Box::new(Expr::SrcInteraction {
                                        event: "textkeydown".into(),
                                    }),
                                    name: "key".into(),
                                }),
                                name: "time_stamp".into(),
                            },
                        ],
                        policy: Some((
                            Expr::Binary {
                                op: BinaryOp::Eq,
                                lhs: Box::new(Expr::Field {
                                    base: Box::new(Expr::Field {
                                        base: Box::new(Expr::SrcInteraction {
                                            event: "textkeydown".into(),
                                        }),
                                        name: "key".into(),
                                    }),
                                    name: "key".into(),
                                }),
                                rhs: Box::new(lit_str("ArrowDown")),
                            },
                            lit_bool(false),
                        )),
                        activation: None,
                    },
                )],
                dynamic: vec![(
                    "ref".into(),
                    Expr::Reference {
                        owner: Some(Box::new(local("$scope3"))),
                        declaration: 0,
                        key: None,
                    },
                )],
                children: vec![],
            }],
        }],
    });
    actor.view.push(Node::Text {
        value: Expr::Call {
            name: "text".into(),
            args: vec![state_expr(1, "observed")],
        },
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![StyleParam {
            name: "--ui-pane-width".into(),
            unit: "px".into(),
            min: 100.0,
            max: 800.0,
        }],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount_frame) = load_and_mount(&program);

    // 1. on:observe ran on mount -> observed == 1!
    assert!(
        mount_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "1"))
    );
    // 2. focus-on-mount emitted FocusNode!
    assert!(mount_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::FocusNode {
            prevent_scroll: true,
            ..
        }
    )));
    // 3. style:--ui-pane-width emitted `style="--ui-pane-width:280px"`!
    assert!(mount_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "style" && value == "--ui-pane-width:280px"
    )));
    // 4. Reference alias resolved `aria-controls` (decl 99) to child input's `id` (`wref-0-_c3-0`)!
    let input_id = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetAttr { name, value, .. } if name == "id" => Some(value.clone()),
            _ => None,
        })
        .expect("input id");
    let aria_ctrl = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetAttr { name, value, .. } if name == "aria-controls" => Some(value.clone()),
            _ => None,
        })
        .expect("aria-controls");
    assert_eq!(aria_ctrl, input_id);

    let key_lid = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener {
                event_name,
                listener_id,
                policy_flags,
                ..
            } if event_name == "keydown" => {
                assert_ne!(policy_flags & POLICY_TEXTKEYDOWN, 0);
                Some(*listener_id)
            }
            _ => None,
        })
        .expect("keydown listener");

    // 5. Pressing ArrowDown returns rc = POLICY_PREVENT_DEFAULT (1), resolves focus target alias, and triggers observe (observed -> 2)!
    let (rc_arrow, arrow_frame) = dispatch_rc(
        &mut rt,
        EventInput::DomEvent {
            listener_id: key_lid,
            payload: EventPayload::Key {
                key: "ArrowDown".into(),
                code: "ArrowDown".into(),
                mods: 0,
                repeat: false,
                composing: false,
                value: "app".into(),
                time_stamp: 1234.5,
            },
        },
    );
    assert_eq!(rc_arrow, i32::from(POLICY_PREVENT_DEFAULT));
    assert!(arrow_frame.effects.iter().any(|e| matches!(
        e,
        EffectIntent::Fetch { operation, body_json, .. }
            if operation == "focus_input" && body_json.contains(&input_id)
    )));
    assert!(
        arrow_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "2"))
    );

    // 6. Pressing 'a' returns rc = 0 (NOT prevented!).
    let (rc_char, _) = dispatch_rc(
        &mut rt,
        EventInput::DomEvent {
            listener_id: key_lid,
            payload: EventPayload::Key {
                key: "a".into(),
                code: "KeyA".into(),
                mods: 0,
                repeat: false,
                composing: false,
                value: "a".into(),
                time_stamp: 1500.0,
            },
        },
    );
    assert_eq!(rc_char, 0);
}

#[test]
fn form_transitions_substring_count_pair_transform_and_formatting() {
    let mut actor = empty_actor("forms");
    let initial_draft = Value::record(vec![("name".into(), Value::Text("Acme".into()))]);
    actor.state.push((
        "editor".into(),
        Value::record(vec![
            ("draft".into(), initial_draft.clone()),
            ("baseline".into(), initial_draft),
            ("dirty".into(), Value::Bool(false)),
            (
                "dirty_fields".into(),
                Value::record(vec![("name".into(), Value::Bool(false))]),
            ),
            (
                "touched".into(),
                Value::record(vec![("name".into(), Value::Bool(false))]),
            ),
            ("submitted".into(), Value::Bool(false)),
            ("generation".into(), Value::Num(0.0)),
            ("baseline_generation".into(), Value::Num(0.0)),
            ("owner".into(), Value::Num(0.0)),
            ("epoch".into(), Value::Num(0.0)),
            (
                "versions".into(),
                Value::record(vec![("name".into(), Value::Num(0.0))]),
            ),
            ("accepted".into(), Value::Num(-1.0)),
            ("server_issues".into(), Value::list(vec![])),
        ]),
    ));
    actor.actions.push(Action {
        name: "rename".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["editor".into(), "draft".into(), "name".into()],
            value: lit_str("Beta"),
        }],
    });
    // Test substring(start, count) with start=4, count=3 on "1234567" -> "567" (previously broken!).
    // Test PairTransform (indexed), format_currency, plural, and form_issues.
    actor.derived.push((
        "sub".into(),
        Expr::Call {
            name: "substring".into(),
            args: vec![lit_str("1234567"), lit_num(4.0), lit_num(3.0)],
        },
    ));
    actor.derived.push((
        "indexed".into(),
        Expr::Call {
            name: "join".into(),
            args: vec![
                Expr::PairTransform {
                    name: "indexed".into(),
                    items: Box::new(Expr::List(vec![lit_str("a"), lit_str("b")])),
                    other: None,
                    first: "v".into(),
                    second: "i".into(),
                    body: Box::new(Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: Box::new(local("v")),
                        rhs: Box::new(Expr::Call {
                            name: "text".into(),
                            args: vec![local("i")],
                        }),
                    }),
                },
                lit_str(","),
            ],
        },
    ));
    actor.derived.push((
        "money".into(),
        Expr::Call {
            name: "format_currency".into(),
            args: vec![
                lit_str("1234567.5"),
                lit_str("USD"),
                Expr::Record(vec![
                    ("rounding".into(), lit_str("half_even")),
                    (
                        "fraction".into(),
                        Expr::Record(vec![("kind".into(), lit_str("currency_default"))]),
                    ),
                ]),
            ],
        },
    ));
    actor.view.push(Node::Element {
        tag: "button".into(),
        attributes: vec![],
        binding: None,
        events: vec![(
            "click".into(),
            EventBinding {
                action: "rename".into(),
                arguments: vec![],
                policy: None,
                activation: None,
            },
        )],
        dynamic: vec![],
        children: vec![
            Node::Text {
                value: Expr::Call {
                    name: "text".into(),
                    args: vec![Expr::Field {
                        base: Box::new(state_expr(0, "editor")),
                        name: "dirty".into(),
                    }],
                },
            },
            Node::Text {
                value: Expr::Derived {
                    index: 0,
                    name: "sub".into(),
                },
            },
            Node::Text {
                value: Expr::Derived {
                    index: 1,
                    name: "indexed".into(),
                },
            },
            Node::Text {
                value: Expr::Derived {
                    index: 2,
                    name: "money".into(),
                },
            },
        ],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount_frame) = load_and_mount(&program);
    let texts: Vec<&str> = mount_frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::CreateText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["false", "567", "a0,b1", "$1,234,567.50"]);

    let btn_lid = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener { listener_id, .. } => Some(*listener_id),
            _ => None,
        })
        .expect("button listener");
    let after = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: btn_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    // Writing editor.draft.name automatically recomputed editor.dirty = true!
    assert!(
        after
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "true"))
    );
}

#[test]
fn wir_v1_backwards_compat_decode() {
    // Construct a minimal WIR1 v1 binary containing a Scope node (no reference_aliases),
    // a Host node (no reference), and no trailing style_params section.
    let mut buf = Vec::new();
    buf.extend_from_slice(b"WIR1");
    buf.extend_from_slice(&1u32.to_le_bytes()); // WIR version 1
    // scalars, operations, data_stores, functions = 0 each
    for _ in 0..4 {
        buf.extend_from_slice(&0u32.to_le_bytes());
    }
    // 1 actor
    buf.extend_from_slice(&1u32.to_le_bytes());
    // actor.name = "legacy"
    buf.extend_from_slice(&6u32.to_le_bytes());
    buf.extend_from_slice(b"legacy");
    // reads, uses, state, scope_fields, derived, resources, resource_order, interactions, actions = 0
    for _ in 0..9 {
        buf.extend_from_slice(&0u32.to_le_bytes());
    }
    // view: 1 Scope node wrapping 1 Host node
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.push(5u8); // Node::Scope
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(b"box");
    buf.extend_from_slice(&1u32.to_le_bytes()); // instance = 1
    // (v1 has NO reference_aliases here)
    // children: 1 Host node
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.push(7u8); // Node::Host
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(b"map"); // operation
    buf.push(0u8); // arg = Expr::Literal(Null)
    buf.push(0u8); // Value::Null
    // event: EventBinding { action: "pick", arguments: [], policy: None }
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(b"pick");
    buf.extend_from_slice(&0u32.to_le_bytes()); // arguments = 0
    buf.push(0u8); // policy = None
    // (v1 has NO reference here)
    buf.extend_from_slice(&0u32.to_le_bytes()); // attributes = 0
    // (v1 has NO trailing style_params)

    let decoded = decode_program(&buf).expect("v1 program must decode");
    assert_eq!(decoded.actors.len(), 1);
    assert!(decoded.style_params.is_empty());
    match &decoded.actors[0].view[0] {
        Node::Scope {
            name,
            reference_aliases,
            children,
            ..
        } => {
            assert_eq!(name, "box");
            assert!(reference_aliases.is_empty());
            assert!(matches!(
                &children[0],
                Node::Host {
                    operation,
                    reference: None,
                    ..
                } if operation == "map"
            ));
        }
        other => panic!("expected Scope node, got {other:?}"),
    }
}

#[test]
fn doc_text_handle_views_builtins_and_anchors_without_text_copy() {
    let mut actor = empty_actor("docs");
    let handle_a = Value::record(vec![
        ("$doc_handle".into(), Value::Num(101.0)),
        ("$doc_kind".into(), Value::Text("doc_text".into())),
        ("length".into(), Value::Num(250_000.0)),
        ("digest".into(), Value::Text("sha256:abc".into())),
        (
            "outline".into(),
            Value::list(vec![Value::record(vec![
                ("node".into(), Value::Text("h1".into())),
                ("level".into(), Value::Num(1.0)),
                ("text".into(), Value::Text("Overview".into())),
            ])]),
        ),
        (
            "nodes".into(),
            Value::record(vec![
                (
                    "p1".into(),
                    Value::record(vec![
                        ("start".into(), Value::Num(0.0)),
                        ("length".into(), Value::Num(20.0)),
                    ]),
                ),
                (
                    "p2".into(),
                    Value::record(vec![
                        ("start".into(), Value::Num(21.0)),
                        ("length".into(), Value::Num(15.0)),
                    ]),
                ),
            ]),
        ),
    ]);
    let handle_b_same_digest = Value::record(vec![
        ("$doc_handle".into(), Value::Num(202.0)),
        ("$doc_kind".into(), Value::Text("doc_text".into())),
        ("length".into(), Value::Num(250_000.0)),
        ("digest".into(), Value::Text("sha256:abc".into())),
    ]);
    assert!(handle_a.is_doc_handle());
    assert!(handle_a.structural_eq(&handle_b_same_digest));

    actor.state.push(("src".into(), handle_a));
    actor
        .state
        .push(("last_event".into(), Value::Text("none".into())));

    // length(src) reads handle metadata in O(1) without copying 250k chars!
    actor.derived.push((
        "char_count".into(),
        Expr::Length(Box::new(state_expr(0, "src"))),
    ));
    actor.derived.push((
        "as_doc_val".into(),
        Expr::Call {
            name: "document_value".into(),
            args: vec![state_expr(0, "src")],
        },
    ));
    actor.derived.push((
        "as_snapshot".into(),
        Expr::Call {
            name: "document_snapshot".into(),
            args: vec![Expr::Derived {
                index: 1,
                name: "as_doc_val".into(),
            }],
        },
    ));
    actor.derived.push((
        "outline_len".into(),
        Expr::Length(Box::new(Expr::Call {
            name: "document_outline".into(),
            args: vec![state_expr(0, "src")],
        })),
    ));
    actor.derived.push((
        "range_ok".into(),
        Expr::Call {
            name: "document_range_valid".into(),
            args: vec![
                state_expr(0, "src"),
                lit_str("rev-1"),
                Expr::Record(vec![
                    ("revision".into(), lit_str("rev-1")),
                    (
                        "start".into(),
                        Expr::Record(vec![
                            ("node".into(), lit_str("p1")),
                            ("offset".into(), lit_num(2.0)),
                        ]),
                    ),
                    (
                        "end".into(),
                        Expr::Record(vec![
                            ("node".into(), lit_str("p2")),
                            ("offset".into(), lit_num(5.0)),
                        ]),
                    ),
                ]),
            ],
        },
    ));
    actor.derived.push((
        "range_bad".into(),
        Expr::Call {
            name: "document_range_valid".into(),
            args: vec![
                state_expr(0, "src"),
                lit_str("rev-1"),
                Expr::Record(vec![
                    ("revision".into(), lit_str("rev-1")),
                    (
                        "start".into(),
                        Expr::Record(vec![
                            ("node".into(), lit_str("p1")),
                            ("offset".into(), lit_num(99.0)),
                        ]),
                    ),
                    (
                        "end".into(),
                        Expr::Record(vec![
                            ("node".into(), lit_str("p2")),
                            ("offset".into(), lit_num(5.0)),
                        ]),
                    ),
                ]),
            ],
        },
    ));

    actor.actions.push(Action {
        name: "on_editor".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["ev".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["last_event".into()],
            value: Expr::Field {
                base: Box::new(local("ev")),
                name: "kind".into(),
            },
        }],
    });

    actor.view.push(Node::Host {
        operation: "document_editor".into(),
        argument: Expr::Record(vec![
            (
                "document".into(),
                Expr::Derived {
                    index: 1,
                    name: "as_doc_val".into(),
                },
            ),
            ("revision".into(), lit_num(3.0)),
        ]),
        event: Box::new(EventBinding {
            action: "on_editor".into(),
            arguments: vec![Expr::SrcInteraction {
                event: "event".into(),
            }],
            policy: None,
            activation: None,
        }),
        reference: Some(Box::new(lit_str("wref-0-1"))),
        attributes: vec![("class".into(), "editor-box".into())],
    });
    actor.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![(
            "anchor".into(),
            Expr::Call {
                name: "key_anchor".into(),
                args: vec![lit_str("wref-0-1"), lit_str("heading-1")],
            },
        )],
        children: vec![Node::Text {
            value: Expr::Call {
                name: "join".into(),
                args: vec![
                    Expr::List(vec![
                        Expr::Derived {
                            index: 0,
                            name: "char_count".into(),
                        },
                        Expr::Derived {
                            index: 3,
                            name: "outline_len".into(),
                        },
                        Expr::Derived {
                            index: 4,
                            name: "range_ok".into(),
                        },
                        Expr::Derived {
                            index: 5,
                            name: "range_bad".into(),
                        },
                        state_expr(1, "last_event"),
                    ]),
                    lit_str("|"),
                ],
            },
        }],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount) = load_and_mount(&program);

    // Verify OP_SYNC_HOST emitted compact opaque handle with $doc_kind = "document_value".
    let sync = mount
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SyncHost {
                operation,
                listener_id,
                arg_json,
                ..
            } if operation == "document_editor" => Some((*listener_id, arg_json.clone())),
            _ => None,
        })
        .expect("SyncHost for document_editor");
    let sync_val = parse_json(&sync.1).expect("parse SyncHost arg");
    let doc_arg = sync_val.get_field("document").expect("document field");
    assert_eq!(doc_arg.get_field("$doc_handle"), Some(&Value::Num(101.0)));
    assert_eq!(
        doc_arg.get_field("$doc_kind"),
        Some(&Value::Text("document_value".into()))
    );

    // Verify key_anchor emitted both data-anchor and data-anchor-spec.
    assert!(mount.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "data-anchor" && value == "wref-0-1"
    )));
    assert!(mount.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "data-anchor-spec" && value.contains("\"key_anchor\"")
    )));

    // Verify derived values rendered cleanly: 250000|1|true|false|none.
    assert!(mount.patches.iter().any(|p| matches!(
        p,
        PatchOp::CreateText { text, .. } if text == "250000|1|true|false|none"
    )));

    // Deliver editor host event -> updates DOM without re-emitting unchanged SyncHost!
    let ev_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: sync.0,
            payload: EventPayload::Json {
                json: r#"{"kind":"selection"}"#.into(),
            },
        },
    );
    assert!(ev_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "250000|1|true|false|selection"
    )));
    assert!(
        !ev_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SyncHost { .. })),
        "unchanged opaque handle must not re-emit SyncHost"
    );
}

#[test]
fn visibility_host_view_and_sync_clipboard_activation() {
    let mut actor = empty_actor("ux");
    actor.state.push(("in_view".into(), Value::Bool(false)));
    actor
        .state
        .push(("copied".into(), Value::Text("idle".into())));

    actor.actions.push(Action {
        name: "on_vis".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["v".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["in_view".into()],
            value: Expr::Field {
                base: Box::new(local("v")),
                name: "visible".into(),
            },
        }],
    });
    actor.actions.push(Action {
        name: "copy_now".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![
            Stmt::Await {
                settled: true,
                effect: OP_MUTATION,
                name: Some("res".into()),
                operation: "clipboard_write".into(),
                argument: Expr::Record(vec![("text".into(), lit_str("hello world"))]),
            },
            Stmt::Set {
                scope: None,
                path: vec!["copied".into()],
                value: Expr::Field {
                    base: Box::new(local("res")),
                    name: "tag".into(),
                },
            },
        ],
    });
    actor.actions.push(Action {
        name: "on_activation".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["ev".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["copied".into()],
            value: Expr::Field {
                base: Box::new(local("ev")),
                name: "tag".into(),
            },
        }],
    });

    actor.view.push(Node::Host {
        operation: "visibility".into(),
        argument: Expr::Record(vec![
            ("enabled".into(), lit_bool(true)),
            ("threshold".into(), lit_num(0.5)),
        ]),
        event: Box::new(EventBinding {
            action: "on_vis".into(),
            arguments: vec![Expr::SrcInteraction {
                event: "event".into(),
            }],
            policy: None,
            activation: None,
        }),
        reference: None,
        attributes: vec![],
    });
    actor.view.push(Node::Element {
        tag: "button".into(),
        attributes: vec![],
        binding: None,
        events: vec![
            (
                "click".into(),
                EventBinding {
                    action: "copy_now".into(),
                    arguments: vec![],
                    policy: None,
                    activation: None,
                },
            ),
            (
                "activation".into(),
                EventBinding {
                    action: "on_activation".into(),
                    arguments: vec![Expr::SrcInteraction {
                        event: "activation".into(),
                    }],
                    policy: None,
                    activation: None,
                },
            ),
        ],
        dynamic: vec![],
        children: vec![Node::Text {
            value: Expr::Call {
                name: "join".into(),
                args: vec![
                    Expr::List(vec![state_expr(0, "in_view"), state_expr(1, "copied")]),
                    lit_str(":"),
                ],
            },
        }],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![OperationSpec {
            name: "clipboard_write".into(),
            kind: OP_MUTATION,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount) = load_and_mount(&program);

    let vis_lid = mount
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SyncHost {
                operation,
                listener_id,
                ..
            } if operation == "visibility" => Some(*listener_id),
            _ => None,
        })
        .expect("visibility SyncHost");

    let (click_lid, act_lid) = (
        mount
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetEventListener {
                    event_name,
                    listener_id,
                    ..
                } if event_name == "click" => Some(*listener_id),
                _ => None,
            })
            .expect("click listener"),
        mount
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetEventListener {
                    event_name,
                    listener_id,
                    policy_flags,
                    ..
                } if event_name == "activation" => {
                    assert_ne!(policy_flags & POLICY_ACTIVATION, 0);
                    Some(*listener_id)
                }
                _ => None,
            })
            .expect("activation listener"),
    );

    // 1. Visibility host event updates state.
    let f1 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: vis_lid,
            payload: EventPayload::Json {
                json: r#"{"visible":true}"#.into(),
            },
        },
    );
    assert!(f1.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "true:idle"
    )));

    // 2. Click emits clipboard_write synchronously in the same WFRM response frame.
    let f2 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: click_lid,
            payload: EventPayload::Pointer {
                mods: 0,
                x: 10.0,
                y: 10.0,
                button: 0,
                buttons: 1,
                pointer_id: 1,
            },
        },
    );
    let effect_id = f2
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                operation,
                body_json,
                ..
            } if operation == "clipboard_write" && body_json.contains("hello world") => {
                Some(*effect_id)
            }
            _ => None,
        })
        .expect("synchronous clipboard_write effect");

    let f3 = deliver_ok(&mut rt, effect_id, r#"{"tag":"Ok","value":"copied"}"#);
    assert!(f3.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "true:Returned"
    )));

    // 3. Direct activation event delivery also works cleanly.
    let f4 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: act_lid,
            payload: EventPayload::Json {
                json: r#"{"tag":"Failed"}"#.into(),
            },
        },
    );
    assert!(f4.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "true:Failed"
    )));
}

#[test]
fn drag_drop_supports_dual_source_target_nodes_for_pointer_and_keyboard() {
    let mut actor = empty_actor("reorder");
    actor
        .state
        .push(("moved".into(), Value::Text("none".into())));
    actor.interactions.push(Interaction {
        name: "reorder".into(),
        action: "move_item".into(),
        accept: Expr::Binary {
            op: BinaryOp::Neq,
            lhs: Box::new(local("$dragSource")),
            rhs: Box::new(local("$dragTarget")),
        },
    });
    actor.actions.push(Action {
        name: "move_item".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["src".into(), "dst".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["moved".into()],
            value: Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(local("src")),
                    rhs: Box::new(lit_str("->")),
                }),
                rhs: Box::new(local("dst")),
            },
        }],
    });

    // Two items that are BOTH drag:source AND drag:target (reorderable list!).
    for item_id in ["item-a", "item-b"] {
        actor.view.push(Node::Element {
            tag: "li".into(),
            attributes: vec![
                ("drag:source".into(), "reorder".into()),
                ("drag:target".into(), "reorder".into()),
            ],
            binding: None,
            events: vec![],
            dynamic: vec![
                ("drag:key".into(), lit_str(item_id)),
                ("drag:value".into(), lit_str(item_id)),
            ],
            children: vec![Node::Text {
                value: lit_str(item_id),
            }],
        });
    }
    actor.view.push(Node::Element {
        tag: "p".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![Node::Text {
            value: state_expr(0, "moved"),
        }],
    });

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount) = load_and_mount(&program);
    let li_ids: Vec<u32> = mount
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::CreateElement { node_id, tag, .. } if tag == "li" => Some(*node_id),
            _ => None,
        })
        .collect();
    assert_eq!(li_ids.len(), 2);

    // Self-drop is rejected by `accept: $dragSource != $dragTarget`.
    let self_drop = dispatch(
        &mut rt,
        EventInput::DragDrop {
            source_node_id: li_ids[0],
            target_node_id: li_ids[0],
        },
    );
    assert!(self_drop.patches.is_empty());

    // Dropping item-a onto item-b (pointer OR keyboard EventInput::DragDrop) succeeds!
    let moved = dispatch(
        &mut rt,
        EventInput::DragDrop {
            source_node_id: li_ids[0],
            target_node_id: li_ids[1],
        },
    );
    assert!(moved.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "item-a->item-b"
    )));
}

#[test]
fn keyed_each_1000_row_reorder_and_update_scales_linearly() {
    use std::time::Instant;

    const ROW_COUNT: usize = 1_000;
    let initial_rows: Vec<Value> = (0..ROW_COUNT)
        .map(|i| {
            Value::record(vec![
                ("id".to_owned(), Value::Text(format!("row-{i:04}"))),
                ("label".to_owned(), Value::Text(format!("Item {i}"))),
                ("rank".to_owned(), Value::Num(i as f64)),
            ])
        })
        .collect();

    let mut actor = empty_actor("table");
    actor.state = vec![
        ("rows".to_owned(), Value::list(initial_rows)),
        ("selected".to_owned(), Value::Text(String::new())),
        ("rev".to_owned(), Value::Num(0.0)),
    ];
    actor.actions = vec![
        Action {
            name: "reverse_and_bump".to_owned(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![
                Stmt::Set {
                    scope: None,
                    path: vec!["rows".to_owned()],
                    value: Expr::Call {
                        name: "reverse".to_owned(),
                        args: vec![state_expr(0, "rows")],
                    },
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["rev".to_owned()],
                    value: Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: Box::new(state_expr(2, "rev")),
                        rhs: Box::new(lit_num(1.0)),
                    },
                },
            ],
        },
        Action {
            name: "select".to_owned(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec!["id".to_owned()],
            body: vec![Stmt::Set {
                scope: None,
                path: vec!["selected".to_owned()],
                value: local("id"),
            }],
        },
    ];
    actor.view = vec![
        Node::Element {
            tag: "button".to_owned(),
            attributes: vec![("id".to_owned(), "reorder-btn".to_owned())],
            binding: None,
            events: vec![(
                "click".to_owned(),
                EventBinding {
                    action: "reverse_and_bump".to_owned(),
                    arguments: vec![],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![],
            children: vec![Node::Text {
                value: state_expr(1, "selected"),
            }],
        },
        Node::Element {
            tag: "ul".to_owned(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Each {
                items: state_expr(0, "rows"),
                name: "row".to_owned(),
                key: Expr::Field {
                    base: Box::new(local("row")),
                    name: "id".to_owned(),
                },
                children: vec![Node::Element {
                    tag: "li".to_owned(),
                    attributes: vec![("class".to_owned(), "row".to_owned())],
                    binding: None,
                    events: vec![
                        (
                            "click".to_owned(),
                            EventBinding {
                                action: "select".to_owned(),
                                arguments: vec![Expr::Field {
                                    base: Box::new(local("row")),
                                    name: "id".to_owned(),
                                }],
                                policy: None,
                                activation: None,
                            },
                        ),
                        (
                            "mouseenter".to_owned(),
                            EventBinding {
                                action: "select".to_owned(),
                                arguments: vec![Expr::Field {
                                    base: Box::new(local("row")),
                                    name: "label".to_owned(),
                                }],
                                policy: None,
                                activation: None,
                            },
                        ),
                    ],
                    dynamic: vec![(
                        "data-key".to_owned(),
                        Expr::Field {
                            base: Box::new(local("row")),
                            name: "id".to_owned(),
                        },
                    )],
                    children: vec![Node::Text {
                        value: Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(Expr::Field {
                                base: Box::new(local("row")),
                                name: "label".to_owned(),
                            }),
                            rhs: Box::new(Expr::Binary {
                                op: BinaryOp::Add,
                                lhs: Box::new(lit_str("#")),
                                rhs: Box::new(state_expr(2, "rev")),
                            }),
                        },
                    }],
                }],
            }],
        },
    ];

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let t_mount = Instant::now();
    let (mut rt, mount) = load_and_mount(&program);
    let mount_ms = t_mount.elapsed().as_millis();

    let created_rows = mount
        .patches
        .iter()
        .filter(|p| matches!(p, PatchOp::CreateElement { tag, .. } if tag == "li"))
        .count();
    assert_eq!(created_rows, ROW_COUNT);

    // Find the reorder button listener and one row click listener (row 500).
    let reorder_listener = mount
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener {
                event_name,
                listener_id,
                ..
            } if event_name == "click" => Some(*listener_id),
            _ => None,
        })
        .expect("reorder button click listener");

    let row_click_listeners: Vec<u32> = mount
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::SetEventListener {
                event_name,
                listener_id,
                ..
            } if event_name == "click" && *listener_id != reorder_listener => Some(*listener_id),
            _ => None,
        })
        .collect();
    assert_eq!(row_click_listeners.len(), ROW_COUNT);

    // Reverse all 1,000 rows AND update every row's text (`#0` -> `#1`).
    let t_reorder = Instant::now();
    let reorder = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: reorder_listener,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let reorder_ms = t_reorder.elapsed().as_millis();

    // Zero DOM elements destroyed or recreated — pure keyed move + text update!
    let recreated = reorder
        .patches
        .iter()
        .filter(|p| {
            matches!(
                p,
                PatchOp::CreateElement { .. } | PatchOp::RemoveNode { .. }
            )
        })
        .count();
    assert_eq!(recreated, 0, "keyed reorder must reuse all 1,000 rows");

    let moved_ops = reorder
        .patches
        .iter()
        .filter(|p| matches!(p, PatchOp::InsertChild { .. }))
        .count();
    assert_eq!(
        moved_ops,
        ROW_COUNT - 1,
        "reversing 1,000 rows should emit exactly 999 InsertChild moves"
    );

    let text_updates = reorder
        .patches
        .iter()
        .filter(|p| matches!(p, PatchOp::SetText { .. }))
        .count();
    assert_eq!(text_updates, ROW_COUNT);

    // Clicking a moved row still invokes `select` with its exact captured `row.id`!
    let pick = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: row_click_listeners[500],
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert!(pick.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "row-0500"
    )));

    // Guard against O(n^2) scaling cliffs (even in unoptimized debug builds).
    assert!(
        mount_ms < 2_000 && reorder_ms < 2_000,
        "1,000-row scaling regression: mount={mount_ms}ms, reorder={reorder_ms}ms"
    );
}

#[test]
fn wir_v4_string_table_roundtrip_shrinks_and_rejects_oob_index() {
    use actor_wasm_runtime::ir_bin::{
        WIR_MAGIC, WIR_VERSION, WIR_VERSION_V3, encode::encode_program_v3,
    };

    let mut actor = empty_actor("repeated_strings");
    actor.state = vec![("status".to_owned(), Value::Text("active".to_owned()))];
    for _ in 0..40 {
        actor.view.push(Node::Element {
            tag: "section".to_owned(),
            attributes: vec![
                ("class".to_owned(), "dashboard-card-container".to_owned()),
                ("data-surface".to_owned(), "primary-workspace".to_owned()),
            ],
            binding: None,
            events: vec![],
            dynamic: vec![("data-status".to_owned(), state_expr(0, "status"))],
            children: vec![Node::Text {
                value: state_expr(0, "status"),
            }],
        });
    }
    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![StyleParam {
            name: "--gap".to_owned(),
            unit: "px".to_owned(),
            min: 0.0,
            max: 1_000_000.0,
        }],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let v3_bytes = encode_program_v3(&program);
    let v4_bytes = encode_program(&program);

    assert_eq!(&v3_bytes[..4], &WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(v3_bytes[4..8].try_into().unwrap()),
        WIR_VERSION_V3
    );
    assert_eq!(&v4_bytes[..4], &WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(v4_bytes[4..8].try_into().unwrap()),
        WIR_VERSION
    );
    assert!(
        v4_bytes.len() < v3_bytes.len(),
        "WIR1 v4 string table ({} B) should be strictly smaller than v3 ({} B)",
        v4_bytes.len(),
        v3_bytes.len()
    );

    let decoded_v3 = decode_program(&v3_bytes).expect("decode v3");
    let decoded_v4 = decode_program(&v4_bytes).expect("decode v4");
    assert_eq!(decoded_v3, program);
    assert_eq!(decoded_v4, program);

    // Malformed v4 with an out-of-bounds string table index must fail cleanly with ERR_INVALID_TAG.
    let mut bad = Vec::new();
    bad.extend_from_slice(&WIR_MAGIC);
    bad.extend_from_slice(&WIR_VERSION.to_le_bytes());
    bad.extend_from_slice(&0u32.to_le_bytes()); // string_table count = 0
    bad.extend_from_slice(&1u32.to_le_bytes()); // scalars count = 1
    bad.extend_from_slice(&99u32.to_le_bytes()); // OOB string table index 99
    bad.push(0u8); // ScalarSpec::Json
    assert_eq!(decode_program(&bad), Err(ERR_INVALID_TAG));
}

#[test]
fn cross_commit_derived_memoization_and_revision_invalidation() {
    use actor_wasm_runtime::{vdom::VdomEngine, vm::Vm};

    let mut actor_a = empty_actor("alpha");
    actor_a.reads = vec!["shared".to_owned()];
    actor_a.state = vec![("n".to_owned(), Value::Num(10.0))];
    actor_a.derived = vec![(
        "sum".to_owned(),
        Expr::Binary {
            op: BinaryOp::Add,
            lhs: Box::new(state_expr(0, "n")),
            rhs: Box::new(Expr::SrcData {
                store: "shared".to_owned(),
                field: "bonus".to_owned(),
            }),
        },
    )];
    actor_a.actions = vec![
        Action {
            name: "noop".to_owned(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![],
        },
        Action {
            name: "inc".to_owned(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::Set {
                scope: None,
                path: vec!["n".to_owned()],
                value: Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(state_expr(0, "n")),
                    rhs: Box::new(lit_num(5.0)),
                },
            }],
        },
    ];
    actor_a.view = vec![
        Node::Text {
            value: Expr::Derived {
                index: 0,
                name: "sum".to_owned(),
            },
        },
        Node::Text {
            value: Expr::Derived {
                index: 0,
                name: "sum".to_owned(),
            },
        },
    ];

    let mut actor_b = empty_actor("beta");
    actor_b.uses.push("cap".to_owned());
    actor_b.state = vec![("tick".to_owned(), Value::Num(0.0))];
    actor_b.actions = vec![
        Action {
            name: "bump_local".to_owned(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::Set {
                scope: None,
                path: vec!["tick".to_owned()],
                value: Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(state_expr(0, "tick")),
                    rhs: Box::new(lit_num(1.0)),
                },
            }],
        },
        Action {
            name: "bump_store".to_owned(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::Invoke {
                capability: "cap".to_owned(),
                store: "shared".to_owned(),
                field: "bonus".to_owned(),
                argument: lit_num(100.0),
            }],
        },
    ];

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![DataStore {
            name: "shared".to_owned(),
            fields: vec![("bonus".to_owned(), Value::Num(2.0))],
        }],
        functions: vec![],
        actors: vec![actor_a, actor_b],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![("cap".to_owned(), "shared".to_owned(), "bonus".to_owned())],
        store_field_types: vec![],
    };

    let mut vm = Vm::new(program);
    let mut vdom = VdomEngine::new(2);
    let mount_patches = vdom.mount_all(&mut vm);
    assert!(mount_patches.iter().any(|p| matches!(
        p,
        PatchOp::CreateText { text, .. } if text == "12"
    )));
    assert_eq!(
        vm.actors[0].derived_evals_total, 1,
        "two uses of same derived during mount should evaluate once"
    );

    // 1. Mutating unrelated actor_b must not invalidate actor_a's derived cache.
    vm.dispatch_action(1, "bump_local", vec![]);
    let _ = vdom.render_dirty(&mut vm);
    assert_eq!(
        vm.eval_expr_fresh(
            0,
            &Expr::Derived {
                index: 0,
                name: "sum".to_owned()
            },
            &[],
            None,
            ""
        )
        .unwrap(),
        Value::Num(12.0)
    );
    assert_eq!(vm.actors[0].derived_evals_total, 1);

    // 2. Running a non-mutating action on actor_a (whose derived does not read SrcAction)
    // still reuses the cached derived across the re-render!
    vm.dispatch_action(0, "noop", vec![]);
    let _ = vdom.render_dirty(&mut vm);
    assert_eq!(vm.actors[0].derived_evals_total, 1);

    // 3. Mutating actor_a state invalidates actor_a's revision and recomputes derived once.
    vm.dispatch_action(0, "inc", vec![]);
    let p_inc = vdom.render_dirty(&mut vm);
    assert!(p_inc.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "17"
    )));
    assert_eq!(vm.actors[0].derived_evals_total, 2);

    // 4. Mutating shared DataStore bumps global_revision and invalidates actor_a's derived cache.
    vm.dispatch_action(1, "bump_store", vec![]);
    let p_store = vdom.render_dirty(&mut vm);
    assert!(p_store.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "115"
    )));
    assert_eq!(vm.actors[0].derived_evals_total, 3);
}

#[test]
fn flat_map_and_set_from_unsorted_deduplicates_and_sorts() {
    use actor_wasm_runtime::value::{FlatMap, FlatSet};

    let map = FlatMap::from_unsorted(vec![
        ("zebra", 3),
        ("alpha", 1),
        ("middle", 2),
        ("alpha", 99),
    ]);
    assert_eq!(map.len(), 3);
    let keys: Vec<&str> = map.keys().copied().collect();
    assert_eq!(keys, vec!["alpha", "middle", "zebra"]);
    assert_eq!(map.get("middle"), Some(&2));
    assert_eq!(map.get("zebra"), Some(&3));

    let set = FlatSet::from_unsorted(vec![5u32, 1, 3, 1, 5, 2]);
    assert!(set.contains(&1));
    assert!(set.contains(&2));
    assert!(set.contains(&3));
    assert!(set.contains(&5));
    assert!(!set.contains(&4));
}

#[cfg(not(feature = "doc-engine"))]
#[test]
fn core_profile_doc_call_returns_clean_disabled_error() {
    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![empty_actor("core_only")],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let (mut rt, _mount) = load_and_mount(&program);
    let req = br#"{"op":"document_parse","text":"hi","format":"plain"}"#;
    let len = rt.set_input_bytes(req).expect("set input");
    assert_eq!(rt.doc_call_from_input(len), 0);
    assert_eq!(
        std::str::from_utf8(rt.output()).unwrap(),
        r#"{"ok":false,"error":"doc_engine_disabled"}"#
    );
}

#[test]
fn wir_v5_typespec_roundtrip_and_v4_backwards_compatibility() {
    use actor_wasm_runtime::ir_bin::{TypeSpec, encode::encode_program_v4};

    let full_schema = TypeSpec::Record(vec![
        ("any".into(), TypeSpec::Any),
        ("unit".into(), TypeSpec::Null),
        ("flag".into(), TypeSpec::Bool),
        ("num".into(), TypeSpec::Number),
        ("count".into(), TypeSpec::Int),
        ("label".into(), TypeSpec::Text),
        ("id".into(), TypeSpec::Scalar("Id".into())),
        ("tags".into(), TypeSpec::List(Box::new(TypeSpec::Text))),
        ("note".into(), TypeSpec::Option(Box::new(TypeSpec::Text))),
        (
            "patch".into(),
            TypeSpec::Patch(vec![("title".into(), TypeSpec::Text)]),
        ),
        (
            "status".into(),
            TypeSpec::Union(vec![
                ("Ok".into(), TypeSpec::Int),
                ("Empty".into(), TypeSpec::Null),
            ]),
        ),
        ("doc".into(), TypeSpec::Document(0)),
        ("doc_val".into(), TypeSpec::Document(1)),
        ("doc_txt".into(), TypeSpec::Document(2)),
        (
            "impossible".into(),
            TypeSpec::Option(Box::new(TypeSpec::Never)),
        ),
    ]);

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![("Id".into(), ScalarSpec::Uuid)],
        operations: vec![
            OperationSpec {
                name: "load_item".into(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: Some(full_schema.clone()),
                item_type: None,
            },
            OperationSpec {
                name: "events".into(),
                kind: OP_STREAM,
                invalidates: vec![],
                output_type: None,
                item_type: Some(TypeSpec::Record(vec![("seq".into(), TypeSpec::Int)])),
            },
        ],
        data_stores: vec![],
        functions: vec![],
        actors: vec![empty_actor("typed")],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    // WIR1 v5 round-trip preserves both output_type and item_type identically.
    let v5_bytes = encode_program(&program);
    assert_eq!(&v5_bytes[..4], b"WIR1");
    assert_eq!(
        u32::from_le_bytes(v5_bytes[4..8].try_into().unwrap()),
        actor_wasm_runtime::ir_bin::WIR_VERSION
    );
    let decoded_v5 = decode_program(&v5_bytes).expect("decode v5");
    assert_eq!(decoded_v5, program);

    // WIR1 v4 and v3 remain backwards-compatible, decoding with None output_type/item_type.
    let v4_bytes = encode_program_v4(&program);
    let decoded_v4 = decode_program(&v4_bytes).expect("decode v4");
    assert_eq!(decoded_v4.operations[0].output_type, None);
    assert_eq!(decoded_v4.operations[1].item_type, None);

    let v3_bytes = actor_wasm_runtime::ir_bin::encode::encode_program_v3(&program);
    let decoded_v3 = decode_program(&v3_bytes).expect("decode v3");
    assert_eq!(decoded_v3.operations[0].output_type, None);
}

#[test]
fn malformed_json_and_schema_mismatch_settle_cleanly_without_stranding() {
    use actor_wasm_runtime::ir_bin::{LIFE_ACTOR, TypeSpec};

    let mut actor = empty_actor("checked_outputs");
    actor.state = vec![
        ("outcome_tag".into(), Value::Text("idle".into())),
        ("outcome_code".into(), Value::Text("".into())),
        ("outcome_retry".into(), Value::Text("".into())),
    ];
    actor.resources = vec![
        Resource {
            name: "profile".into(),
            operation: "get_profile".into(),
            op_kind: OP_QUERY,
            query: None,
            argument: Expr::Record(vec![]),
            when: None,
            watch: None,
            ready: None,
            family: None,
            cursor: None,
            cache: None,
            data_parents: vec![],
        },
        Resource {
            name: "feed".into(),
            operation: "stream_feed".into(),
            op_kind: OP_STREAM,
            query: None,
            argument: Expr::Record(vec![]),
            when: None,
            watch: None,
            ready: None,
            family: None,
            cursor: None,
            cache: None,
            data_parents: vec![],
        },
    ];
    actor.resource_order = vec!["profile".into(), "feed".into()];
    actor.actions = vec![Action {
        name: "fetch_now".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![
            Stmt::Await {
                settled: true,
                effect: OP_QUERY,
                name: Some("res".into()),
                operation: "get_profile".into(),
                argument: Expr::Record(vec![]),
            },
            Stmt::Set {
                scope: None,
                path: vec!["outcome_tag".into()],
                value: Expr::Field {
                    base: Box::new(local("res")),
                    name: "tag".into(),
                },
            },
            Stmt::Set {
                scope: None,
                path: vec!["outcome_code".into()],
                value: Expr::Field {
                    base: Box::new(Expr::Field {
                        base: Box::new(local("res")),
                        name: "value".into(),
                    }),
                    name: "code".into(),
                },
            },
            Stmt::Set {
                scope: None,
                path: vec!["outcome_retry".into()],
                value: Expr::Field {
                    base: Box::new(Expr::Field {
                        base: Box::new(local("res")),
                        name: "value".into(),
                    }),
                    name: "retry".into(),
                },
            },
        ],
    }];
    actor.view = vec![
        Node::Text {
            value: Expr::Call {
                name: "join".into(),
                args: vec![
                    Expr::List(vec![
                        Expr::SrcResource {
                            name: "profile".into(),
                            member: "status".into(),
                        },
                        Expr::SrcResource {
                            name: "profile".into(),
                            member: "pending".into(),
                        },
                        Expr::SrcResource {
                            name: "feed".into(),
                            member: "status".into(),
                        },
                        Expr::SrcAction {
                            name: "fetch_now".into(),
                            member: "pending".into(),
                        },
                        state_expr(0, "outcome_tag"),
                        state_expr(1, "outcome_code"),
                        state_expr(2, "outcome_retry"),
                    ]),
                    lit_str("|"),
                ],
            },
        },
        Node::Element {
            tag: "button".into(),
            attributes: vec![],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "fetch_now".into(),
                    arguments: vec![],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![],
            children: vec![],
        },
    ];

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![
            OperationSpec {
                name: "get_profile".into(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: Some(TypeSpec::Record(vec![
                    ("id".into(), TypeSpec::Int),
                    ("name".into(), TypeSpec::Text),
                ])),
                item_type: None,
            },
            OperationSpec {
                name: "stream_feed".into(),
                kind: OP_STREAM,
                invalidates: vec![],
                output_type: None,
                item_type: Some(TypeSpec::Record(vec![("seq".into(), TypeSpec::Int)])),
            },
        ],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount) = load_and_mount(&program);
    let profile_eid = mount
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                operation,
                ..
            } if operation == "get_profile" => Some(*effect_id),
            _ => None,
        })
        .expect("profile fetch");
    let feed_eid = mount
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                operation,
                ..
            } if operation == "stream_feed" => Some(*effect_id),
            _ => None,
        })
        .expect("feed stream fetch");
    let btn_lid = mount
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener { listener_id, .. } => Some(*listener_id),
            _ => None,
        })
        .expect("button listener");

    // 1. Malformed JSON on resource settles cleanly as error (not stuck loading) and removes pending effect!
    let f_bad_res = deliver_ok(&mut rt, profile_eid, "{malformed json");
    assert_eq!(f_bad_res.telemetry.active_effects, 1); // only stream_feed remains
    assert!(f_bad_res.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text.starts_with("error|false|loading|false|idle")
    )));

    // 2. Wrong-shaped JSON on settled action settles as Failed { code: "protocol", retry: "never" }!
    let f_click1 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: btn_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let act_eid1 = f_click1
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch { effect_id, .. } => Some(*effect_id),
            _ => None,
        })
        .expect("action fetch 1");
    let f_wrong_shape = deliver_ok(&mut rt, act_eid1, r#"{"id":"not-an-int","name":"Ada"}"#);
    assert_eq!(f_wrong_shape.telemetry.active_effects, 1);
    assert!(f_wrong_shape.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text.ends_with("|false|Failed|protocol|never")
    )));

    // 3. Extra unexpected record key also rejected as protocol failure!
    let f_click2 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: btn_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let act_eid2 = f_click2
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch { effect_id, .. } => Some(*effect_id),
            _ => None,
        })
        .expect("action fetch 2");
    let f_extra_key = deliver_ok(&mut rt, act_eid2, r#"{"id":7,"name":"Ada","extra":true}"#);
    assert_eq!(f_extra_key.telemetry.active_effects, 1);
    assert!(f_extra_key.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text.ends_with("|false|Failed|protocol|never")
    )));

    // 4. Valid JSON takes the Returned path cleanly!
    let f_click3 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: btn_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let act_eid3 = f_click3
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch { effect_id, .. } => Some(*effect_id),
            _ => None,
        })
        .expect("action fetch 3");
    let f_valid = deliver_ok(&mut rt, act_eid3, r#"{"id":7,"name":"Ada"}"#);
    assert!(f_valid.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text.contains("|false|Returned|")
    )));

    // 5. Stream resource: valid item succeeds, wrong-shaped item cancels stream & settles error!
    let f_stream_ok = deliver_ok(&mut rt, feed_eid, r#"{"seq":1}"#);
    assert_eq!(f_stream_ok.telemetry.active_effects, 1);
    let f_stream_bad = deliver_ok(&mut rt, feed_eid, r#"{"seq":"bad"}"#);
    assert_eq!(f_stream_bad.telemetry.active_effects, 0);
    assert!(
        f_stream_bad
            .effects
            .iter()
            .any(|e| matches!(e, EffectIntent::Cancel { effect_id } if *effect_id == feed_eid))
    );
    assert!(f_stream_bad.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text.contains("|error|false|Returned|")
    )));
}

#[test]
fn dispatched_mutation_unknown_completion_settles_unknown_not_safe_retry() {
    use actor_wasm_runtime::ir_bin::LIFE_ACTOR;

    let mut actor = empty_actor("mutations");
    actor.state = vec![
        ("tag".into(), Value::Text("idle".into())),
        ("detail".into(), Value::Text("".into())),
    ];
    actor.actions = vec![Action {
        name: "save".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![
            Stmt::Await {
                settled: true,
                effect: OP_MUTATION,
                name: Some("res".into()),
                operation: "save_record".into(),
                argument: Expr::Record(vec![]),
            },
            Stmt::Set {
                scope: None,
                path: vec!["tag".into()],
                value: Expr::Field {
                    base: Box::new(local("res")),
                    name: "tag".into(),
                },
            },
            Stmt::Match {
                is_option: false,
                value: local("res"),
                arms: vec![
                    MatchArm {
                        pattern: MatchPattern::Named("Unknown".into()),
                        binding: Some("u".into()),
                        body: vec![Stmt::Set {
                            scope: None,
                            path: vec!["detail".into()],
                            value: Expr::Field {
                                base: Box::new(local("u")),
                                name: "id".into(),
                            },
                        }],
                    },
                    MatchArm {
                        pattern: MatchPattern::Named("Failed".into()),
                        binding: Some("f".into()),
                        body: vec![Stmt::Set {
                            scope: None,
                            path: vec!["detail".into()],
                            value: Expr::Binary {
                                op: BinaryOp::Add,
                                lhs: Box::new(Expr::Binary {
                                    op: BinaryOp::Add,
                                    lhs: Box::new(Expr::Field {
                                        base: Box::new(local("f")),
                                        name: "code".into(),
                                    }),
                                    rhs: Box::new(lit_str(":")),
                                }),
                                rhs: Box::new(Expr::Field {
                                    base: Box::new(local("f")),
                                    name: "retry".into(),
                                }),
                            },
                        }],
                    },
                    MatchArm {
                        pattern: MatchPattern::Default,
                        binding: None,
                        body: vec![Stmt::Set {
                            scope: None,
                            path: vec!["detail".into()],
                            value: lit_str("other"),
                        }],
                    },
                ],
            },
        ],
    }];
    actor.view = vec![
        Node::Text {
            value: Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(state_expr(0, "tag")),
                    rhs: Box::new(lit_str("|")),
                }),
                rhs: Box::new(state_expr(1, "detail")),
            },
        },
        Node::Element {
            tag: "button".into(),
            attributes: vec![],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "save".into(),
                    arguments: vec![],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![],
            children: vec![],
        },
    ];

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![OperationSpec {
            name: "save_record".into(),
            kind: OP_MUTATION,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount) = load_and_mount(&program);
    let btn_lid = mount
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener { listener_id, .. } => Some(*listener_id),
            _ => None,
        })
        .expect("button listener");

    let trigger_and_error = |rt: &mut Runtime, code: &str| -> String {
        let f = dispatch(
            rt,
            EventInput::DomEvent {
                listener_id: btn_lid,
                payload: EventPayload::None { mods: 0 },
            },
        );
        let eid = f
            .effects
            .iter()
            .find_map(|e| match e {
                EffectIntent::Fetch { effect_id, .. } => Some(*effect_id),
                _ => None,
            })
            .expect("mutation fetch");
        let f_err = deliver_err(rt, eid, code, "err");
        f_err
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetText { text, .. } => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default()
    };

    // Dispatched mutation without refusal evidence -> Outcome::Unknown (NEVER Failed retry:safe).
    let txt_unknown = trigger_and_error(&mut rt, "unknown_completion");
    assert!(
        txt_unknown.starts_with("Unknown|effect-"),
        "expected Unknown receipt, got {txt_unknown}"
    );
    let txt_unknown_alias = trigger_and_error(&mut rt, "unknown");
    assert!(
        txt_unknown_alias.starts_with("Unknown|effect-"),
        "expected Unknown receipt, got {txt_unknown_alias}"
    );

    // Explicit refusal / pre-dispatch / auth codes map cleanly.
    assert_eq!(trigger_and_error(&mut rt, "denied"), "Failed|denied:never");
    assert_eq!(
        trigger_and_error(&mut rt, "auth_required"),
        "Failed|auth_required:explicit"
    );
    assert_eq!(
        trigger_and_error(&mut rt, "conflict"),
        "Failed|conflict:safe"
    );
    assert_eq!(
        trigger_and_error(&mut rt, "DOCUMENT_OWNER"),
        "Failed|protocol:never"
    );
}

#[test]
fn scope_unmount_and_remount_cancels_pending_effects_and_blocks_late_responses() {
    use actor_wasm_runtime::ir_bin::{LIFE_ACTOR, LIFE_SCOPE, UnaryOp};

    let mut actor = empty_actor("scoped_ownership");
    actor.state = vec![
        ("show".into(), Value::Bool(true)),
        ("applied".into(), Value::Bool(false)),
        ("actor_done".into(), Value::Bool(false)),
    ];
    actor.scope_fields = vec![(0, vec![("draft".into(), Value::Text("v1".into()))])];
    actor.actions = vec![
        Action {
            name: "toggle".into(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::Set {
                scope: None,
                path: vec!["show".into()],
                value: Expr::Unary {
                    op: UnaryOp::Not,
                    val: Box::new(state_expr(0, "show")),
                },
            }],
        },
        // Scope-owned two-step action: Await step1 -> set applied=true -> Await step2!
        Action {
            name: "scoped_save".into(),
            scope: Some(0),
            concurrency: CONC_DROP,
            lifetime: LIFE_SCOPE,
            params: vec!["scope_id".into()],
            body: vec![
                Stmt::Await {
                    settled: true,
                    effect: OP_QUERY,
                    name: Some("r1".into()),
                    operation: "step1".into(),
                    argument: Expr::Record(vec![]),
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["applied".into()],
                    value: Expr::Literal(Value::Bool(true)),
                },
                Stmt::Await {
                    settled: true,
                    effect: OP_MUTATION,
                    name: Some("r2".into()),
                    operation: "step2_mutation".into(),
                    argument: Expr::Record(vec![]),
                },
            ],
        },
        // Actor-lifetime action triggered from inside scope MUST survive scope unmount!
        Action {
            name: "actor_bg".into(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![
                Stmt::Await {
                    settled: true,
                    effect: OP_QUERY,
                    name: Some("bg".into()),
                    operation: "bg_op".into(),
                    argument: Expr::Record(vec![]),
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["actor_done".into()],
                    value: Expr::Literal(Value::Bool(true)),
                },
            ],
        },
    ];
    actor.view = vec![
        Node::Text {
            value: Expr::Call {
                name: "join".into(),
                args: vec![
                    Expr::List(vec![
                        state_expr(0, "show"),
                        state_expr(1, "applied"),
                        state_expr(2, "actor_done"),
                        Expr::SrcAction {
                            name: "scoped_save".into(),
                            member: "pending".into(),
                        },
                    ]),
                    lit_str("|"),
                ],
            },
        },
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "toggle".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "toggle".into(),
                    arguments: vec![],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![],
            children: vec![],
        },
        Node::If {
            condition: state_expr(0, "show"),
            yes: vec![Node::Scope {
                name: "Editor".into(),
                instance: 0,
                reference_aliases: vec![],
                children: vec![
                    Node::Element {
                        tag: "button".into(),
                        attributes: vec![("id".into(), "save".into())],
                        binding: None,
                        events: vec![(
                            "click".into(),
                            EventBinding {
                                action: "scoped_save".into(),
                                arguments: vec![local("$scope0")],
                                policy: None,
                                activation: None,
                            },
                        )],
                        dynamic: vec![],
                        children: vec![],
                    },
                    Node::Element {
                        tag: "button".into(),
                        attributes: vec![("id".into(), "bg".into())],
                        binding: None,
                        events: vec![(
                            "click".into(),
                            EventBinding {
                                action: "actor_bg".into(),
                                arguments: vec![],
                                policy: None,
                                activation: None,
                            },
                        )],
                        dynamic: vec![],
                        children: vec![],
                    },
                ],
            }],
            no: vec![],
        },
    ];

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![
            OperationSpec {
                name: "step1".into(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            },
            OperationSpec {
                name: "step2_mutation".into(),
                kind: OP_MUTATION,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            },
            OperationSpec {
                name: "bg_op".into(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            },
        ],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount) = load_and_mount(&program);
    let find_button_lid = |patches: &[PatchOp], id_val: &str| -> u32 {
        let nid = patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetAttr {
                    node_id,
                    name,
                    value,
                } if name == "id" && value == id_val => Some(*node_id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing button {id_val}"));
        patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetEventListener {
                    node_id,
                    listener_id,
                    ..
                } if *node_id == nid => Some(*listener_id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing listener for {id_val}"))
    };

    let toggle_lid = find_button_lid(&mount.patches, "w-0--toggle");
    let save_lid = find_button_lid(&mount.patches, "w-0-i2_3a1_2fc0-save");
    let bg_lid = find_button_lid(&mount.patches, "w-0-i2_3a1_2fc0-bg");

    // 1. Start both scope-owned `scoped_save` and actor-lifetime `actor_bg`.
    let f_save = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: save_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let save_eid = f_save
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                operation,
                ..
            } if operation == "step1" => Some(*effect_id),
            _ => None,
        })
        .expect("step1 fetch");
    assert!(f_save.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "true|false|false|true"
    )));

    let f_bg = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: bg_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let bg_eid = f_bg
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                operation,
                ..
            } if operation == "bg_op" => Some(*effect_id),
            _ => None,
        })
        .expect("bg_op fetch");
    assert_eq!(f_bg.telemetry.active_effects, 2);

    // 2. Unmount the scope (`show = false`):
    //    - `scoped_save` MUST be cancelled (EffectIntent::Cancel emitted, pending=false).
    //    - `actor_bg` (LIFE_ACTOR) MUST survive!
    let f_unmount = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: toggle_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert!(
        f_unmount
            .effects
            .iter()
            .any(|e| matches!(e, EffectIntent::Cancel { effect_id } if *effect_id == save_eid)),
        "expected Cancel for scope-owned effect {save_eid}, got {:?}",
        f_unmount.effects
    );
    assert!(
        !f_unmount
            .effects
            .iter()
            .any(|e| matches!(e, EffectIntent::Cancel { effect_id } if *effect_id == bg_eid)),
        "actor-lifetime effect {bg_eid} must not be cancelled on scope unmount"
    );
    assert_eq!(f_unmount.telemetry.active_effects, 1);
    assert!(f_unmount.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "false|false|false|false"
    )));

    // 3. Remount the scope (`show = true`) under a new generation.
    let f_remount = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: toggle_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert!(f_remount.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "true|false|false|false"
    )));

    // 4. Late response to the retired `save_eid` MUST be completely ignored:
    //    must NOT mutate `applied`, must NOT emit follow-up `step2_mutation`!
    let f_late = deliver_ok(&mut rt, save_eid, r#"{"ok":true}"#);
    assert!(
        f_late.effects.is_empty(),
        "late response to retired scope must never issue follow-up mutation: {:?}",
        f_late.effects
    );
    assert!(f_late.patches.is_empty());

    // 5. Actor-lifetime `bg_eid` still completes cleanly after unmount/remount!
    let f_bg_done = deliver_ok(&mut rt, bg_eid, r#"{"done":true}"#);
    assert_eq!(f_bg_done.telemetry.active_effects, 0);
    assert!(f_bg_done.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "true|false|true|false"
    )));
}

#[test]
fn integer_scalar_wire_validation_accepts_exact_numbers_and_canonical_strings() {
    use actor_wasm_runtime::{
        ir_bin::TypeSpec,
        value::{ScalarSpec, validate_value},
    };
    let scalars = vec![(
        "Int32".to_owned(),
        ScalarSpec::Integer {
            bits: 32,
            signed: true,
        },
    )];
    let ty = TypeSpec::Scalar("Int32".to_owned());
    assert_eq!(
        validate_value(&Value::Num(42.0), &ty, &scalars),
        Ok(Value::Text("42".to_owned()))
    );
    assert_eq!(
        validate_value(&Value::Num(-7.0), &ty, &scalars),
        Ok(Value::Text("-7".to_owned()))
    );
    assert_eq!(
        validate_value(&Value::Text("42".to_owned()), &ty, &scalars),
        Ok(Value::Text("42".to_owned()))
    );
    assert!(validate_value(&Value::Text("not-an-int".to_owned()), &ty, &scalars).is_err());
    assert!(validate_value(&Value::Num(42.5), &ty, &scalars).is_err());
    assert!(validate_value(&Value::Num(3_000_000_000.0), &ty, &scalars).is_err());
}

#[test]
fn parse_and_validate_json_preserves_exact_64bit_integers_and_rejects_floats() {
    use actor_wasm_runtime::{
        ir_bin::TypeSpec,
        value::{ScalarSpec, parse_and_validate_json},
    };
    let scalars = vec![
        (
            "Int64".to_owned(),
            ScalarSpec::Integer {
                bits: 64,
                signed: true,
            },
        ),
        (
            "Uint64".to_owned(),
            ScalarSpec::Integer {
                bits: 64,
                signed: false,
            },
        ),
    ];
    let i64_ty = TypeSpec::Scalar("Int64".to_owned());
    let u64_ty = TypeSpec::Scalar("Uint64".to_owned());

    // Exact 64-bit integers beyond IEEE 754 f64 safe range (2^53) MUST NOT round.
    assert_eq!(
        parse_and_validate_json("9007199254740993", &i64_ty, &scalars),
        Ok(Value::Text("9007199254740993".to_owned()))
    );
    assert_eq!(
        parse_and_validate_json("9223372036854775807", &i64_ty, &scalars),
        Ok(Value::Text("9223372036854775807".to_owned()))
    );
    assert_eq!(
        parse_and_validate_json("-9223372036854775808", &i64_ty, &scalars),
        Ok(Value::Text("-9223372036854775808".to_owned()))
    );
    assert_eq!(
        parse_and_validate_json("18446744073709551615", &u64_ty, &scalars),
        Ok(Value::Text("18446744073709551615".to_owned()))
    );

    // Canonical integer strings remain accepted (for in-WASM doc_engine).
    assert_eq!(
        parse_and_validate_json("\"9007199254740993\"", &i64_ty, &scalars),
        Ok(Value::Text("9007199254740993".to_owned()))
    );
    assert_eq!(
        parse_and_validate_json("\"-9223372036854775808\"", &i64_ty, &scalars),
        Ok(Value::Text("-9223372036854775808".to_owned()))
    );

    // Fractional, exponent, and out-of-range tokens MUST be rejected.
    for bad in [
        "1.0",
        "1.5",
        "1e5",
        "1E5",
        "9007199254740993.0",
        "9223372036854775808",
        "-9223372036854775809",
    ] {
        assert!(
            parse_and_validate_json(bad, &i64_ty, &scalars).is_err(),
            "signed i64 must reject {bad}"
        );
    }
    assert!(parse_and_validate_json("-1", &u64_ty, &scalars).is_err());
    assert!(parse_and_validate_json("18446744073709551616", &u64_ty, &scalars).is_err());

    // Nested records, lists, options, patches, and unions preserve exact 64-bit tokens.
    let nested_ty = TypeSpec::Record(vec![
        ("id".to_owned(), i64_ty.clone()),
        ("opt".to_owned(), TypeSpec::Option(Box::new(i64_ty.clone()))),
        ("list".to_owned(), TypeSpec::List(Box::new(i64_ty.clone()))),
        (
            "union".to_owned(),
            TypeSpec::Union(vec![
                ("Big".to_owned(), u64_ty.clone()),
                ("None".to_owned(), TypeSpec::Null),
            ]),
        ),
        (
            "patch".to_owned(),
            TypeSpec::Patch(vec![("seq".to_owned(), i64_ty.clone())]),
        ),
    ]);
    let raw = r#"{
        "id": 9007199254740993,
        "opt": -9223372036854775808,
        "list": [9007199254740993, 9223372036854775807],
        "union": {"tag": "Big", "value": 18446744073709551615},
        "patch": {"seq": 9007199254740995}
    }"#;
    let decoded = parse_and_validate_json(raw, &nested_ty, &scalars).expect("nested decode");
    assert_eq!(
        decoded.get_field("id"),
        Some(&Value::Text("9007199254740993".to_owned()))
    );
    assert_eq!(
        decoded.get_field("opt"),
        Some(&Value::Text("-9223372036854775808".to_owned()))
    );
    assert_eq!(
        decoded.get_field("list"),
        Some(&Value::list(vec![
            Value::Text("9007199254740993".to_owned()),
            Value::Text("9223372036854775807".to_owned()),
        ]))
    );
    assert_eq!(
        decoded
            .get_field("union")
            .and_then(|v| v.get_field("value")),
        Some(&Value::Text("18446744073709551615".to_owned()))
    );
    assert_eq!(
        decoded.get_field("patch").and_then(|v| v.get_field("seq")),
        Some(&Value::Text("9007199254740995".to_owned()))
    );

    // Duplicate object keys are rejected by schema-directed decoding.
    assert!(
        parse_and_validate_json(
            r#"{"id":1,"id":2}"#,
            &TypeSpec::Record(vec![("id".to_owned(), i64_ty)]),
            &scalars
        )
        .is_err()
    );
}

#[test]
fn mutation_malformed_or_wrong_schema_response_settles_unknown_while_query_settles_protocol() {
    use actor_wasm_runtime::ir_bin::TypeSpec;

    let mut actor = empty_actor("outcomes");
    actor
        .state
        .push(("status".into(), Value::Text("idle".into())));
    actor.state.push(("seq".into(), Value::Num(0.0)));
    let bump_seq = Stmt::Set {
        scope: None,
        path: vec!["seq".into()],
        value: Expr::Binary {
            op: BinaryOp::Add,
            lhs: Box::new(state_expr(1, "seq")),
            rhs: Box::new(lit_num(1.0)),
        },
    };
    let outcome_match = Stmt::Match {
        value: local("res"),
        is_option: false,
        arms: vec![
            MatchArm {
                pattern: MatchPattern::Named("Returned".into()),
                binding: Some("v".into()),
                body: vec![
                    bump_seq.clone(),
                    Stmt::Set {
                        scope: None,
                        path: vec!["status".into()],
                        value: Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(lit_str("returned:")),
                            rhs: Box::new(Expr::Field {
                                base: Box::new(local("v")),
                                name: "id".into(),
                            }),
                        },
                    },
                ],
            },
            MatchArm {
                pattern: MatchPattern::Named("Unknown".into()),
                binding: Some("u".into()),
                body: vec![
                    bump_seq.clone(),
                    Stmt::Set {
                        scope: None,
                        path: vec!["status".into()],
                        value: Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(lit_str("unknown:")),
                            rhs: Box::new(Expr::Field {
                                base: Box::new(local("u")),
                                name: "id".into(),
                            }),
                        },
                    },
                ],
            },
            MatchArm {
                pattern: MatchPattern::Named("Failed".into()),
                binding: Some("p".into()),
                body: vec![
                    bump_seq,
                    Stmt::Set {
                        scope: None,
                        path: vec!["status".into()],
                        value: Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(lit_str("failed:")),
                            rhs: Box::new(Expr::Field {
                                base: Box::new(local("p")),
                                name: "code".into(),
                            }),
                        },
                    },
                ],
            },
        ],
    };

    actor.actions.push(Action {
        name: "run_mut".into(),
        scope: None,
        params: vec![],
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        body: vec![
            Stmt::Await {
                effect: OP_MUTATION,
                operation: "save_item".into(),
                argument: Expr::Record(vec![]),
                settled: true,
                name: Some("res".into()),
            },
            outcome_match.clone(),
        ],
    });
    actor.actions.push(Action {
        name: "run_query".into(),
        scope: None,
        params: vec![],
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        body: vec![
            Stmt::Await {
                effect: OP_QUERY,
                operation: "load_item".into(),
                argument: Expr::Record(vec![]),
                settled: true,
                name: Some("res".into()),
            },
            outcome_match.clone(),
        ],
    });
    actor.actions.push(Action {
        name: "on_activate".into(),
        scope: None,
        params: vec!["res".into()],
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        body: vec![outcome_match],
    });

    actor.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![
            Node::Element {
                tag: "button".into(),
                attributes: vec![("id".into(), "btn_mut".into())],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "run_mut".into(),
                        arguments: vec![],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![],
                children: vec![],
            },
            Node::Element {
                tag: "button".into(),
                attributes: vec![("id".into(), "btn_query".into())],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "run_query".into(),
                        arguments: vec![],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![],
                children: vec![],
            },
            Node::Element {
                tag: "button".into(),
                attributes: vec![("id".into(), "btn_act".into())],
                binding: None,
                events: vec![(
                    "activation".into(),
                    EventBinding {
                        action: "on_activate".into(),
                        arguments: vec![Expr::SrcInteraction {
                            event: "activation".into(),
                        }],
                        policy: None,
                        activation: Some(("activate_item".into(), Expr::Record(vec![]))),
                    },
                )],
                dynamic: vec![],
                children: vec![],
            },
            Node::Element {
                tag: "span".into(),
                attributes: vec![("id".into(), "out".into())],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![Node::Text {
                    value: Expr::Call {
                        name: "join".into(),
                        args: vec![
                            Expr::List(vec![state_expr(1, "seq"), state_expr(0, "status")]),
                            lit_str("|"),
                        ],
                    },
                }],
            },
        ],
    });

    let item_schema = TypeSpec::Record(vec![(
        "id".to_owned(),
        TypeSpec::Scalar("Int64".to_owned()),
    )]);
    let program = Program {
        value_profile: Default::default(),
        scalars: vec![(
            "Int64".to_owned(),
            ScalarSpec::Integer {
                bits: 64,
                signed: true,
            },
        )],
        operations: vec![
            OperationSpec {
                name: "save_item".into(),
                kind: OP_MUTATION,
                invalidates: vec![],
                output_type: Some(item_schema.clone()),
                item_type: None,
            },
            OperationSpec {
                name: "load_item".into(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: Some(item_schema.clone()),
                item_type: None,
            },
            OperationSpec {
                name: "activate_item".into(),
                kind: OP_MUTATION,
                invalidates: vec![],
                output_type: Some(item_schema),
                item_type: None,
            },
        ],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount) = load_and_mount(&program);
    let find_lid = |id_val: &str| -> u32 {
        let scoped = format!("w-0--{id_val}");
        let nid = mount
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetAttr {
                    node_id,
                    name,
                    value,
                } if name == "id" && value == &scoped => Some(*node_id),
                _ => None,
            })
            .unwrap();
        mount
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetEventListener {
                    node_id,
                    listener_id,
                    ..
                } if *node_id == nid => Some(*listener_id),
                _ => None,
            })
            .unwrap()
    };
    let click = |rt: &mut Runtime, lid: u32| -> u32 {
        let frame = dispatch(
            rt,
            EventInput::DomEvent {
                listener_id: lid,
                payload: EventPayload::None { mods: 0 },
            },
        );
        frame
            .effects
            .iter()
            .find_map(|e| match e {
                EffectIntent::Fetch { effect_id, .. } => Some(*effect_id),
                _ => None,
            })
            .expect("expected Fetch effect")
    };
    let last_text = |frame: &ResponseFrame| -> String {
        frame
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetText { text, .. } => Some(text.clone()),
                _ => None,
            })
            .expect("expected SetText patch")
    };

    let mut_lid = find_lid("btn_mut");
    let query_lid = find_lid("btn_query");
    let act_lid = find_lid("btn_act");

    // 1. Mutation + malformed JSON => Outcome::Unknown (NOT Failed(protocol)).
    let eid1 = click(&mut rt, mut_lid);
    let f1 = deliver_ok(&mut rt, eid1, "{not valid json");
    assert_eq!(last_text(&f1), format!("1|unknown:effect-{eid1}"));

    // 2. Mutation + wrong-schema JSON (fractional float / missing field) => Outcome::Unknown.
    let eid2 = click(&mut rt, mut_lid);
    let f2 = deliver_ok(&mut rt, eid2, r#"{"id": 1.0}"#);
    assert_eq!(last_text(&f2), format!("2|unknown:effect-{eid2}"));

    // 3. Activation (OP_MUTATION) + wrong-schema JSON => Outcome::Unknown.
    let eid3 = click(&mut rt, act_lid);
    let f3 = deliver_ok(&mut rt, eid3, r#"{"wrong": true}"#);
    assert_eq!(last_text(&f3), format!("3|unknown:effect-{eid3}"));

    // 4. Query + malformed JSON => Failed(protocol).
    let eid4 = click(&mut rt, query_lid);
    let f4 = deliver_ok(&mut rt, eid4, "{not valid json");
    assert_eq!(last_text(&f4), "4|failed:protocol");

    // 5. Query + wrong-schema JSON => Failed(protocol).
    let eid5 = click(&mut rt, query_lid);
    let f5 = deliver_ok(&mut rt, eid5, r#"{"id": 1e5}"#);
    assert_eq!(last_text(&f5), "5|failed:protocol");

    // 6. Query + exact 64-bit integer beyond 2^53 => Returned with exact digits verbatim!
    let eid6 = click(&mut rt, query_lid);
    let f6 = deliver_ok(&mut rt, eid6, r#"{"id": 9007199254740993}"#);
    assert_eq!(last_text(&f6), "6|returned:9007199254740993");
}

#[test]
fn deliver_tagged_response_preserves_exact_int64_and_rejects_dup_keys_trailing_garbage_and_bad_variants()
 {
    use actor_wasm_runtime::ir_bin::TypeSpec;

    // 1. Wire codec roundtrip + malformed binary rejection.
    let encoded = encode_deliver_tagged_response(42, "Updated", r#"{"id":9007199254740993}"#);
    assert_eq!(
        decode_deliver_tagged_response(&encoded),
        Ok((
            42,
            "Updated".to_owned(),
            r#"{"id":9007199254740993}"#.to_owned()
        ))
    );
    assert_eq!(
        decode_deliver_tagged_response(&encoded[..encoded.len() - 1]),
        Err(ERR_TRUNCATED)
    );
    let mut with_trailing = encoded;
    with_trailing.push(0);
    assert_eq!(
        decode_deliver_tagged_response(&with_trailing),
        Err(ERR_TRAILING_BYTES)
    );

    // 2. Build actor testing Wire v2 tagged union receipts on mutation, non-union mutation, and query.
    let mut actor = empty_actor("tagged_receipts");
    actor
        .state
        .push(("status".into(), Value::Text("idle".into())));
    actor.state.push(("seq".into(), Value::Num(0.0)));
    let bump_seq = Stmt::Set {
        scope: None,
        path: vec!["seq".into()],
        value: Expr::Binary {
            op: BinaryOp::Add,
            lhs: Box::new(state_expr(1, "seq")),
            rhs: Box::new(lit_num(1.0)),
        },
    };
    let receipt_match = Stmt::Match {
        value: local("res"),
        is_option: false,
        arms: vec![
            MatchArm {
                pattern: MatchPattern::Named("Returned".into()),
                binding: Some("u".into()),
                body: vec![
                    bump_seq.clone(),
                    Stmt::Match {
                        value: local("u"),
                        is_option: false,
                        arms: vec![
                            MatchArm {
                                pattern: MatchPattern::Named("Updated".into()),
                                binding: Some("payload".into()),
                                body: vec![Stmt::Set {
                                    scope: None,
                                    path: vec!["status".into()],
                                    value: Expr::Binary {
                                        op: BinaryOp::Add,
                                        lhs: Box::new(lit_str("updated:")),
                                        rhs: Box::new(Expr::Field {
                                            base: Box::new(local("payload")),
                                            name: "id".into(),
                                        }),
                                    },
                                }],
                            },
                            MatchArm {
                                pattern: MatchPattern::Named("NotFound".into()),
                                binding: None,
                                body: vec![Stmt::Set {
                                    scope: None,
                                    path: vec!["status".into()],
                                    value: lit_str("not_found"),
                                }],
                            },
                        ],
                    },
                ],
            },
            MatchArm {
                pattern: MatchPattern::Named("Unknown".into()),
                binding: Some("u".into()),
                body: vec![
                    bump_seq.clone(),
                    Stmt::Set {
                        scope: None,
                        path: vec!["status".into()],
                        value: Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(lit_str("unknown:")),
                            rhs: Box::new(Expr::Field {
                                base: Box::new(local("u")),
                                name: "id".into(),
                            }),
                        },
                    },
                ],
            },
            MatchArm {
                pattern: MatchPattern::Named("Failed".into()),
                binding: Some("p".into()),
                body: vec![
                    bump_seq,
                    Stmt::Set {
                        scope: None,
                        path: vec!["status".into()],
                        value: Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(lit_str("failed:")),
                            rhs: Box::new(Expr::Field {
                                base: Box::new(local("p")),
                                name: "code".into(),
                            }),
                        },
                    },
                ],
            },
        ],
    };

    actor.actions.push(Action {
        name: "run_mut".into(),
        scope: None,
        params: vec![],
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        body: vec![
            Stmt::Await {
                effect: OP_MUTATION,
                operation: "patch_company".into(),
                argument: Expr::Record(vec![]),
                settled: true,
                name: Some("res".into()),
            },
            receipt_match.clone(),
        ],
    });
    actor.actions.push(Action {
        name: "run_non_union".into(),
        scope: None,
        params: vec![],
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        body: vec![
            Stmt::Await {
                effect: OP_MUTATION,
                operation: "plain_mutation".into(),
                argument: Expr::Record(vec![]),
                settled: true,
                name: Some("res".into()),
            },
            receipt_match.clone(),
        ],
    });
    actor.actions.push(Action {
        name: "run_query".into(),
        scope: None,
        params: vec![],
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        body: vec![
            Stmt::Await {
                effect: OP_QUERY,
                operation: "query_union".into(),
                argument: Expr::Record(vec![]),
                settled: true,
                name: Some("res".into()),
            },
            receipt_match,
        ],
    });

    actor.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![
            Node::Element {
                tag: "button".into(),
                attributes: vec![("id".into(), "btn_mut".into())],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "run_mut".into(),
                        arguments: vec![],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![],
                children: vec![],
            },
            Node::Element {
                tag: "button".into(),
                attributes: vec![("id".into(), "btn_non_union".into())],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "run_non_union".into(),
                        arguments: vec![],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![],
                children: vec![],
            },
            Node::Element {
                tag: "button".into(),
                attributes: vec![("id".into(), "btn_query".into())],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "run_query".into(),
                        arguments: vec![],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![],
                children: vec![],
            },
            Node::Element {
                tag: "span".into(),
                attributes: vec![("id".into(), "out".into())],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![Node::Text {
                    value: Expr::Call {
                        name: "join".into(),
                        args: vec![
                            Expr::List(vec![state_expr(1, "seq"), state_expr(0, "status")]),
                            lit_str("|"),
                        ],
                    },
                }],
            },
        ],
    });

    let id_record = TypeSpec::Record(vec![(
        "id".to_owned(),
        TypeSpec::Scalar("Int64".to_owned()),
    )]);
    let union_schema = TypeSpec::Union(vec![
        ("Updated".to_owned(), id_record.clone()),
        ("NotFound".to_owned(), TypeSpec::Null),
    ]);
    let program = Program {
        value_profile: Default::default(),
        scalars: vec![(
            "Int64".to_owned(),
            ScalarSpec::Integer {
                bits: 64,
                signed: true,
            },
        )],
        operations: vec![
            OperationSpec {
                name: "patch_company".into(),
                kind: OP_MUTATION,
                invalidates: vec![],
                output_type: Some(union_schema.clone()),
                item_type: None,
            },
            OperationSpec {
                name: "plain_mutation".into(),
                kind: OP_MUTATION,
                invalidates: vec![],
                output_type: Some(id_record),
                item_type: None,
            },
            OperationSpec {
                name: "query_union".into(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: Some(union_schema),
                item_type: None,
            },
        ],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let (mut rt, mount) = load_and_mount(&program);
    let find_lid = |id_val: &str| -> u32 {
        let scoped = format!("w-0--{id_val}");
        let nid = mount
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetAttr {
                    node_id,
                    name,
                    value,
                } if name == "id" && value == &scoped => Some(*node_id),
                _ => None,
            })
            .unwrap();
        mount
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetEventListener {
                    node_id,
                    listener_id,
                    ..
                } if *node_id == nid => Some(*listener_id),
                _ => None,
            })
            .unwrap()
    };
    let click = |rt: &mut Runtime, lid: u32| -> u32 {
        let frame = dispatch(
            rt,
            EventInput::DomEvent {
                listener_id: lid,
                payload: EventPayload::None { mods: 0 },
            },
        );
        frame
            .effects
            .iter()
            .find_map(|e| match e {
                EffectIntent::Fetch { effect_id, .. } => Some(*effect_id),
                _ => None,
            })
            .expect("expected Fetch effect")
    };
    let last_text = |frame: &ResponseFrame| -> String {
        frame
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetText { text, .. } => Some(text.clone()),
                _ => None,
            })
            .expect("expected SetText patch")
    };

    let mut_lid = find_lid("btn_mut");
    let non_union_lid = find_lid("btn_non_union");
    let query_lid = find_lid("btn_query");

    // 1. Tagged receipt with 64-bit integer beyond 2^53 preserves exact string "9007199254740993"!
    let eid1 = click(&mut rt, mut_lid);
    let f1 = deliver_tagged(&mut rt, eid1, "Updated", r#"{"id": 9007199254740993}"#);
    assert_eq!(last_text(&f1), "1|updated:9007199254740993");

    // 2. Tagged receipt with null payload ("NotFound") succeeds cleanly!
    let eid2 = click(&mut rt, mut_lid);
    let f2 = deliver_tagged(&mut rt, eid2, "NotFound", "null");
    assert_eq!(last_text(&f2), "2|not_found");

    // 3. Tagged receipt with duplicate JSON keys is rejected -> mutation settles as Outcome::Unknown!
    let eid3 = click(&mut rt, mut_lid);
    let f3 = deliver_tagged(&mut rt, eid3, "Updated", r#"{"id":1,"id":2}"#);
    assert_eq!(last_text(&f3), format!("3|unknown:effect-{eid3}"));

    // 4. Tagged receipt with trailing garbage breakout attempt is rejected -> Outcome::Unknown!
    let eid4 = click(&mut rt, mut_lid);
    let f4 = deliver_tagged(
        &mut rt,
        eid4,
        "NotFound",
        r#"null},"tag":"Other","value":1"#,
    );
    assert_eq!(last_text(&f4), format!("4|unknown:effect-{eid4}"));

    // 5. Tagged receipt with unknown variant is rejected -> Outcome::Unknown!
    let eid5 = click(&mut rt, mut_lid);
    let f5 = deliver_tagged(&mut rt, eid5, "BogusVariant", r#"{"id":1}"#);
    assert_eq!(last_text(&f5), format!("5|unknown:effect-{eid5}"));

    // 6. Tagged receipt on non-union output schema is rejected -> Outcome::Unknown!
    let eid6 = click(&mut rt, non_union_lid);
    let f6 = deliver_tagged(&mut rt, eid6, "Updated", r#"{"id":1}"#);
    assert_eq!(last_text(&f6), format!("6|unknown:effect-{eid6}"));

    // 7. Query tagged receipt with duplicate keys / unknown variant settles as Failed(protocol).
    let eid7 = click(&mut rt, query_lid);
    let f7 = deliver_tagged(&mut rt, eid7, "Updated", r#"{"id":1,"id":2}"#);
    assert_eq!(last_text(&f7), "7|failed:protocol");

    let eid8 = click(&mut rt, query_lid);
    let f8 = deliver_tagged(&mut rt, eid8, "UnknownVariant", "null");
    assert_eq!(last_text(&f8), "8|failed:protocol");

    // 8. Query tagged receipt with exact 64-bit integer preserves verbatim digits!
    let eid9 = click(&mut rt, query_lid);
    let f9 = deliver_tagged(&mut rt, eid9, "Updated", r#"{"id": 9007199254740993}"#);
    assert_eq!(last_text(&f9), "9|updated:9007199254740993");

    // 9. C-ABI export smoke check (unloaded global runtime returns clean error without panicking).
    assert_eq!(actor_wasm_runtime::actor_dispose(), 0);
    assert!(actor_wasm_runtime::actor_deliver_tagged_response(0) < 0);
}

#[test]
fn wir_profile_is_validated_and_scoped_to_each_loaded_program() {
    use actor_wasm_runtime::{
        ir_bin::{MAX_INPUT_BYTES, WIR_PROFILE_VERSION},
        value::ValueProfile,
    };
    let mut p = Program {
        value_profile: ValueProfile::Complete,
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let mut runtime = Runtime::new();
    let mut encoded = encode_program(&p);
    assert_eq!(&encoded[4..8], &WIR_PROFILE_VERSION.to_le_bytes());
    assert_eq!(
        decode_program(&encoded).unwrap().value_profile,
        ValueProfile::Complete
    );
    let len = runtime.set_input_bytes(&encoded).unwrap();
    assert_eq!(runtime.load_program_from_input(len), 0);
    assert_eq!(runtime.mount(), 0);
    assert!(runtime.reserve_input(MAX_INPUT_BYTES + 1).is_some());
    let huge = encode_deliver_response(999, &format!("\"{}\"", "a".repeat(MAX_INPUT_BYTES)));
    assert!(huge.len() > MAX_INPUT_BYTES);
    let huge_len = runtime.set_input_bytes(&huge).unwrap();
    assert!(runtime.input_capacity() > MAX_INPUT_BYTES);
    assert_eq!(runtime.deliver_response_from_input(huge_len), 0);
    assert!(
        runtime.input_capacity() <= 1024 * 1024,
        "oversized input buffer should be released after delivery, got {}",
        runtime.input_capacity()
    );
    encoded[8] = 7;
    assert_eq!(decode_program(&encoded).unwrap_err(), ERR_INVALID_TAG);
    p.value_profile = ValueProfile::Bounded;
    let len = runtime.set_input_bytes(&encode_program(&p)).unwrap();
    assert_eq!(runtime.load_program_from_input(len), 0);
    assert!(runtime.reserve_input(MAX_INPUT_BYTES + 1).is_none());
}

#[test]
fn b06_unauthorized_src_data_and_invoke_fail_closed_and_dirtying_is_scoped() {
    use actor_wasm_runtime::{ir_bin::ERR_RUNTIME, vdom::VdomEngine, vm::Vm};

    // 1. Unauthorized Expr::SrcData in view render fails closed with ERR_RUNTIME / READ_DENIED.
    let mut reader_denied = empty_actor("sneaky_view");
    reader_denied.view.push(Node::Text {
        value: Expr::SrcData {
            store: "secret".into(),
            field: "token".into(),
        },
    });
    let prog_view = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![DataStore {
            name: "secret".into(),
            fields: vec![("token".into(), Value::Text("top-secret".into()))],
        }],
        functions: vec![],
        actors: vec![reader_denied],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let bytes = encode_program(&prog_view);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("READ_DENIED"));

    // 2. Unauthorized Expr::SrcData, Stmt::Invoke, and Stmt::InvokeUpdate in actions all fail closed.
    let mut attacker = empty_actor("attacker");
    attacker
        .state
        .push(("leaked".into(), Value::Text("none".into())));
    attacker.actions.push(Action {
        name: "steal_read".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["leaked".into()],
            value: Expr::SrcData {
                store: "secret".into(),
                field: "token".into(),
            },
        }],
    });
    attacker.actions.push(Action {
        name: "forged_invoke".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Invoke {
            capability: "write_secret".into(),
            store: "secret".into(),
            field: "token".into(),
            argument: lit_str("pwned"),
        }],
    });
    attacker.actions.push(Action {
        name: "forged_invoke_update".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::InvokeUpdate {
            capability: "write_secret".into(),
            store: "secret".into(),
            field: "token".into(),
            binding: "cur".into(),
            current: lit_str("cur"),
            value: lit_str("pwned2"),
        }],
    });

    // Authorized writer + authorized reader + unrelated actor with empty `reads`.
    let mut writer = empty_actor("writer");
    writer.uses.push("write_secret".into());
    writer.actions.push(Action {
        name: "update_secret".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Invoke {
            capability: "write_secret".into(),
            store: "secret".into(),
            field: "token".into(),
            argument: lit_str("rotated"),
        }],
    });

    let mut authorized_reader = empty_actor("reader");
    authorized_reader.reads.push("secret".into());
    authorized_reader.view.push(Node::Text {
        value: Expr::SrcData {
            store: "secret".into(),
            field: "token".into(),
        },
    });

    let unrelated = empty_actor("unrelated"); // reads is empty!

    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![DataStore {
            name: "secret".into(),
            fields: vec![("token".into(), Value::Text("initial".into()))],
        }],
        functions: vec![],
        actors: vec![attacker, writer, authorized_reader, unrelated],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![("write_secret".into(), "secret".into(), "token".into())],
        store_field_types: vec![],
    };

    let mut vm = Vm::new(prog);
    let mut vdom = VdomEngine::new(4);
    let _ = vdom.mount_all(&mut vm);

    // Clear dirty flags across all actors before testing.
    for a in &mut vm.actors {
        a.dirty = false;
    }

    // Unauthorized read fails closed with READ_DENIED.
    vm.dispatch_action(0, "steal_read", vec![]);
    assert_eq!(vm.take_last_error().as_deref(), Some("READ_DENIED"));
    assert_eq!(vm.actors[0].state[0], Value::Text("none".into()));

    // Unauthorized Invoke fails closed with CAP_DENIED and does not modify data store.
    vm.dispatch_action(0, "forged_invoke", vec![]);
    assert_eq!(vm.take_last_error().as_deref(), Some("CAP_DENIED"));
    assert_eq!(
        vm.data_stores.get("secret").and_then(|s| s.get("token")),
        Some(&Value::Text("initial".into()))
    );

    // Unauthorized InvokeUpdate fails closed with CAP_DENIED and does not modify data store.
    vm.dispatch_action(0, "forged_invoke_update", vec![]);
    assert_eq!(vm.take_last_error().as_deref(), Some("CAP_DENIED"));
    assert_eq!(
        vm.data_stores.get("secret").and_then(|s| s.get("token")),
        Some(&Value::Text("initial".into()))
    );

    // Authorized Invoke writes store and ONLY dirties actor 2 (`reads: ["secret"]`),
    // NOT actor 3 (`reads: []`) and NOT actor 0 (`reads: []`).
    for a in &mut vm.actors {
        a.dirty = false;
    }
    vm.dispatch_action(1, "update_secret", vec![]);
    assert_eq!(vm.last_error(), None);
    assert_eq!(
        vm.data_stores.get("secret").and_then(|s| s.get("token")),
        Some(&Value::Text("rotated".into()))
    );
    assert!(vm.actors[2].dirty, "authorized reader must be dirtied");
    assert!(
        !vm.actors[3].dirty,
        "unrelated actor with empty reads must NOT be dirtied"
    );
    assert!(
        !vm.actors[0].dirty,
        "non-reader actor with empty reads must NOT be dirtied"
    );
}

#[test]
fn b07_stmt_invalidate_is_actor_scoped_and_never_reads_other_actors_queries() {
    use actor_wasm_runtime::vm::Vm;

    // Actor 0 ("attacker") has its own query `q_own` (query="shared_q") and an action
    // that runs Stmt::Invalidate with a predicate that traps (1/0 => MATH_DOMAIN) if
    // it ever sees Actor 1's private secret data ("secret-b").
    let mut attacker = empty_actor("attacker");
    attacker.resources.push(Resource {
        name: "own_res".into(),
        operation: "shared_q".into(),
        op_kind: OP_QUERY,
        query: Some("shared_q".into()),
        argument: Expr::Record(vec![("who".into(), lit_str("a"))]),
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    attacker.actions.push(Action {
        name: "probe_invalidate".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Invalidate {
            query: "shared_q".into(),
            input: "inp".into(),
            result: "res".into(),
            // If predicate ever ran against Actor 1's private data ("secret-b"),
            // it would trigger MATH_DOMAIN (1/0). Against Actor 0's data ("public-a"),
            // it returns true cleanly!
            predicate: Expr::If {
                cond: Box::new(Expr::Binary {
                    op: BinaryOp::Eq,
                    lhs: Box::new(local("res")),
                    rhs: Box::new(lit_str("secret-b")),
                }),
                yes: Box::new(Expr::Binary {
                    op: BinaryOp::Div,
                    lhs: Box::new(lit_num(1.0)),
                    rhs: Box::new(lit_num(0.0)),
                }),
                no: Box::new(lit_bool(true)),
            },
            targets: vec![],
        }],
    });
    attacker.actions.push(Action {
        name: "admitted_mutation".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Await {
            settled: false,
            effect: OP_MUTATION,
            name: None,
            operation: "mutate_shared".into(),
            argument: Expr::Record(vec![]),
        }],
    });

    // Actor 1 ("victim") has BOTH a root resource and a family resource on `shared_q`.
    let mut victim = empty_actor("victim");
    victim.resources.push(Resource {
        name: "victim_root".into(),
        operation: "shared_q".into(),
        op_kind: OP_QUERY,
        query: Some("shared_q".into()),
        argument: Expr::Record(vec![("who".into(), lit_str("b"))]),
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    victim.resources.push(Resource {
        name: "victim_fam".into(),
        operation: "shared_q".into(),
        op_kind: OP_QUERY,
        query: Some("shared_q".into()),
        argument: Expr::List(vec![Expr::Record(vec![("id".into(), lit_str("k1"))])]),
        when: None,
        watch: None,
        ready: None,
        family: Some(FamilyOptions {
            key: "id".into(),
            max_instances: 4,
        }),
        cursor: None,
        cache: None,
        data_parents: vec![],
    });

    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![OperationSpec {
            name: "mutate_shared".into(),
            kind: OP_MUTATION,
            invalidates: vec![(vec!["shared_q".into()], None)],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![],
        functions: vec![],
        actors: vec![attacker, victim],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };

    let mut vm = Vm::new(prog);
    vm.flush_all_resources();
    let initial_effects = vm.take_effects();
    for eff in initial_effects {
        if let EffectIntent::Fetch {
            effect_id,
            actor_idx,
            ..
        } = eff
        {
            let payload = if actor_idx == 0 {
                r#""public-a""#
            } else {
                r#""secret-b""#
            };
            vm.deliver_response(effect_id, payload).unwrap();
        }
    }
    let _ = vm.take_effects();

    // Attacker runs Stmt::Invalidate:
    // - MUST NOT trap (proving victim's private data was NEVER passed to attacker's predicate!)
    // - MUST invalidate attacker's own resource
    // - MUST NOT invalidate victim's root or family resources
    vm.dispatch_action(0, "probe_invalidate", vec![]);
    assert_eq!(
        vm.last_error(),
        None,
        "attacker predicate must never inspect victim's private query data"
    );
    vm.flush_all_resources();
    let effects = vm.take_effects();
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, EffectIntent::Fetch { actor_idx: 0, .. })),
        "calling actor's own resource must still invalidate and refetch"
    );
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, EffectIntent::Fetch { actor_idx: 1, .. })),
        "other actor's resources must NOT be invalidated by Stmt::Invalidate"
    );

    // Complete actor 0's refetch, then verify admitted mutation (`trigger_op_invalidations`)
    // still invalidates across actors as intended.
    for eff in effects {
        if let EffectIntent::Fetch { effect_id, .. } = eff {
            vm.deliver_response(effect_id, r#""public-a-2""#).unwrap();
        }
    }
    let _ = vm.take_effects();

    vm.dispatch_action(0, "admitted_mutation", vec![]);
    let mut_eff = vm
        .take_effects()
        .into_iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                operation,
                ..
            } if operation == "mutate_shared" => Some(effect_id),
            _ => None,
        })
        .expect("mutation effect");
    vm.deliver_response(mut_eff, "null").unwrap();
    let post_mut_effects = vm.take_effects();
    assert!(
        post_mut_effects
            .iter()
            .any(|e| matches!(e, EffectIntent::Fetch { actor_idx: 1, .. })),
        "admitted mutation invalidations must remain intact"
    );
}

#[test]
fn monotonic_counters_fail_closed_on_overflow_without_wrapping() {
    use actor_wasm_runtime::vm::Vm;

    let mut actor = empty_actor("counter_actor");
    actor.uses.push("set_store".into());
    actor.state.push(("x".into(), Value::Num(0.0)));
    actor.resources.push(Resource {
        name: "q".into(),
        operation: "fetch_q".into(),
        op_kind: OP_QUERY,
        query: Some("fetch_q".into()),
        argument: Expr::Record(vec![]),
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    actor.actions.push(Action {
        name: "do_await".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Await {
            settled: false,
            effect: OP_MUTATION,
            name: None,
            operation: "op".into(),
            argument: Expr::Record(vec![]),
        }],
    });
    actor.actions.push(Action {
        name: "do_set".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["x".into()],
            value: lit_num(42.0),
        }],
    });
    actor.actions.push(Action {
        name: "do_invoke".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Invoke {
            capability: "set_store".into(),
            store: "shared".into(),
            field: "v".into(),
            argument: lit_num(99.0),
        }],
    });

    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![DataStore {
            name: "shared".into(),
            fields: vec![("v".into(), Value::Num(1.0))],
        }],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![("set_store".into(), "shared".into(), "v".into())],
        store_field_types: vec![],
    };

    // 1. next_effect_id overflow on Stmt::Await fails closed without wrapping or emitting Fetch.
    let mut vm = Vm::new(prog.clone());
    vm.next_effect_id = u32::MAX;
    vm.dispatch_action(0, "do_await", vec![]);
    assert_eq!(vm.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    assert_eq!(vm.next_effect_id, u32::MAX, "next_effect_id must not wrap");
    assert!(
        vm.take_effects().is_empty(),
        "must not emit Fetch on overflow"
    );

    // 2. global_revision overflow on bump_global_revision and Stmt::Invoke fails closed.
    let mut vm = Vm::new(prog.clone());
    vm.global_revision = u64::MAX;
    vm.bump_global_revision();
    assert_eq!(vm.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    assert_eq!(
        vm.global_revision,
        u64::MAX,
        "global_revision must not wrap"
    );
    vm.dispatch_action(0, "do_invoke", vec![]);
    assert_eq!(vm.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    assert_eq!(
        vm.data_stores.get("shared").and_then(|s| s.get("v")),
        Some(&Value::Num(1.0)),
        "store must not be mutated on counter overflow"
    );

    // 3. actor.revision overflow on Stmt::Set fails closed without mutating state.
    let mut vm = Vm::new(prog.clone());
    vm.actors[0].revision = u64::MAX;
    vm.dispatch_action(0, "do_set", vec![]);
    assert_eq!(vm.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    assert_eq!(
        vm.actors[0].revision,
        u64::MAX,
        "actor revision must not wrap"
    );
    assert_eq!(
        vm.actors[0].state[0],
        Value::Num(0.0),
        "state must not be mutated on counter overflow"
    );

    // 4. next_scope_gen overflow on ensure_scope_mounted fails closed and returns 0.
    let mut vm = Vm::new(prog.clone());
    vm.actors[0].next_scope_gen = u64::MAX;
    let scope_gen = vm.ensure_scope_mounted(0, "/c1");
    assert_eq!(scope_gen, 0);
    assert_eq!(vm.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    assert_eq!(
        vm.actors[0].next_scope_gen,
        u64::MAX,
        "next_scope_gen must not wrap"
    );
    assert!(vm.scope_generation(0, "/c1").is_none());

    // 5. cell.generation overflow on resource query start fails closed without emitting Fetch.
    let mut vm = Vm::new(prog);
    vm.actors[0].resources.get_mut("q").unwrap().root.generation = u32::MAX;
    vm.flush_all_resources();
    assert_eq!(vm.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    assert_eq!(
        vm.actors[0].resources.get("q").unwrap().root.generation,
        u32::MAX,
        "cell generation must not wrap"
    );
    assert!(
        vm.take_effects().is_empty(),
        "must not emit Fetch on overflow"
    );
}

#[test]
fn expr_let_uses_parallel_outer_env_semantics_and_preserves_letlazy() {
    use actor_wasm_runtime::vm::Vm;

    let actor = empty_actor("let_actor");
    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let mut vm = Vm::new(prog);

    // Parallel let: outer x = 10; let x = 1, y = x in x + y => 1 + 10 = 11 (NOT 1 + 1 = 2).
    let parallel_expr = Expr::Let {
        bindings: vec![("x".into(), lit_num(1.0)), ("y".into(), local("x"))],
        body: Box::new(Expr::Binary {
            op: BinaryOp::Add,
            lhs: Box::new(local("x")),
            rhs: Box::new(local("y")),
        }),
    };
    let outer_locals = vec![("x".to_owned(), Value::Num(10.0))];
    let val = vm
        .eval_expr_fresh(0, &parallel_expr, &outer_locals, None, "")
        .expect("parallel let eval");
    assert_eq!(val, Value::Num(11.0));

    // $letlazy deferred error: untaken branch avoids reading $letlazy0 => succeeds with outer value;
    // AND $letlazy1 reads outer x (10), not shadowed sibling x (1).
    let lazy_untaken = Expr::Let {
        bindings: vec![
            ("x".into(), lit_num(1.0)),
            (
                "$letlazy0".into(),
                Expr::Binary {
                    op: BinaryOp::Div,
                    lhs: Box::new(lit_num(1.0)),
                    rhs: Box::new(lit_num(0.0)),
                },
            ),
            ("$letlazy1".into(), local("x")),
        ],
        body: Box::new(Expr::If {
            cond: Box::new(lit_bool(false)),
            yes: Box::new(local("$letlazy0")),
            no: Box::new(Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(local("x")),
                rhs: Box::new(local("$letlazy1")),
            }),
        }),
    };
    let val_lazy = vm
        .eval_expr_fresh(0, &lazy_untaken, &outer_locals, None, "")
        .expect("lazy let untaken");
    assert_eq!(val_lazy, Value::Num(11.0));

    // Reading the erroring $letlazy0 binding still raises the deferred division error.
    let lazy_taken = Expr::Let {
        bindings: vec![(
            "$letlazy0".into(),
            Expr::Binary {
                op: BinaryOp::Div,
                lhs: Box::new(lit_num(1.0)),
                rhs: Box::new(lit_num(0.0)),
            },
        )],
        body: Box::new(local("$letlazy0")),
    };
    assert_eq!(
        vm.eval_expr_fresh(0, &lazy_taken, &[], None, ""),
        Err("division error".to_owned())
    );
}

#[test]
fn capability_binding_enforces_exact_store_and_field_on_invoke_and_invoke_update() {
    let mut actor = empty_actor("writer");
    actor.uses.push("write_a".into());
    actor.actions = vec![
        Action {
            name: "valid_invoke".into(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::Invoke {
                capability: "write_a".into(),
                store: "store_a".into(),
                field: "f1".into(),
                argument: lit_str("ok-invoke"),
            }],
        },
        Action {
            name: "valid_invoke_update".into(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::InvokeUpdate {
                capability: "write_a".into(),
                store: "store_a".into(),
                field: "f1".into(),
                binding: "cur".into(),
                current: lit_str("ignored"),
                value: lit_str("ok-update"),
            }],
        },
        Action {
            name: "bad_store_invoke".into(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::Invoke {
                capability: "write_a".into(),
                store: "store_b".into(),
                field: "f2".into(),
                argument: lit_str("pwned"),
            }],
        },
        Action {
            name: "bad_field_invoke".into(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::Invoke {
                capability: "write_a".into(),
                store: "store_a".into(),
                field: "f2".into(),
                argument: lit_str("pwned"),
            }],
        },
        Action {
            name: "bad_store_invoke_update".into(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::InvokeUpdate {
                capability: "write_a".into(),
                store: "store_b".into(),
                field: "f2".into(),
                binding: "cur".into(),
                current: lit_str("ignored"),
                value: lit_str("pwned"),
            }],
        },
        Action {
            name: "bad_field_invoke_update".into(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::InvokeUpdate {
                capability: "write_a".into(),
                store: "store_a".into(),
                field: "f2".into(),
                binding: "cur".into(),
                current: lit_str("ignored"),
                value: lit_str("pwned"),
            }],
        },
    ];

    let prog = Program {
        data_stores: vec![
            DataStore {
                name: "store_a".into(),
                fields: vec![
                    ("f1".into(), Value::Text("init-a1".into())),
                    ("f2".into(), Value::Text("init-a2".into())),
                ],
            },
            DataStore {
                name: "store_b".into(),
                fields: vec![("f2".into(), Value::Text("init-b2".into()))],
            },
        ],
        actors: vec![actor],
        capabilities: vec![("write_a".into(), "store_a".into(), "f1".into())],
        store_field_types: vec![],
        ..Program::default()
    };

    // WIR1 v10 round-trip preserves capability bindings; empty capabilities stays v7.
    let bytes_v10 = encode_program(&prog);
    assert_eq!(
        u32::from_le_bytes(bytes_v10[4..8].try_into().unwrap()),
        actor_wasm_runtime::ir_bin::WIR_CAP_TABLE_VERSION
    );
    let decoded = decode_program(&bytes_v10).expect("decode v10");
    assert_eq!(decoded, prog);

    let bytes_v7 = encode_program(&Program {
        actors: vec![empty_actor("plain")],
        ..Program::default()
    });
    assert_eq!(
        u32::from_le_bytes(bytes_v7[4..8].try_into().unwrap()),
        actor_wasm_runtime::ir_bin::WIR_VERSION
    );

    let mut vm = actor_wasm_runtime::vm::Vm::new(decoded);
    for bad in [
        "bad_store_invoke",
        "bad_field_invoke",
        "bad_store_invoke_update",
        "bad_field_invoke_update",
    ] {
        vm.dispatch_action(0, bad, vec![]);
        assert_eq!(
            vm.take_last_error().as_deref(),
            Some("CAP_DENIED"),
            "{bad} must fail closed with CAP_DENIED"
        );
    }
    assert_eq!(
        vm.data_stores.get("store_a").and_then(|s| s.get("f2")),
        Some(&Value::Text("init-a2".into()))
    );
    assert_eq!(
        vm.data_stores.get("store_b").and_then(|s| s.get("f2")),
        Some(&Value::Text("init-b2".into()))
    );

    // Authorized (store_a, f1) works for both Invoke and InvokeUpdate.
    vm.dispatch_action(0, "valid_invoke", vec![]);
    assert!(vm.take_last_error().is_none());
    assert_eq!(
        vm.data_stores.get("store_a").and_then(|s| s.get("f1")),
        Some(&Value::Text("ok-invoke".into()))
    );
    vm.dispatch_action(0, "valid_invoke_update", vec![]);
    assert!(vm.take_last_error().is_none());
    assert_eq!(
        vm.data_stores.get("store_a").and_then(|s| s.get("f1")),
        Some(&Value::Text("ok-update".into()))
    );
}

#[test]
fn letlazy_untaken_branch_burns_zero_eval_budget_and_taken_branch_memoizes() {
    let mut actor = empty_actor("main");
    actor
        .derived
        .push(("expensive_derived".into(), lit_num(999.0)));

    let prog = Program {
        functions: vec![Function {
            name: "spin".into(),
            params: vec!["n".into()],
            body: Expr::If {
                cond: Box::new(Expr::Binary {
                    op: BinaryOp::Lte,
                    lhs: Box::new(local("n")),
                    rhs: Box::new(lit_num(0.0)),
                }),
                yes: Box::new(lit_num(10.0)),
                no: Box::new(Expr::UserCall {
                    name: "spin".into(),
                    args: vec![Expr::Binary {
                        op: BinaryOp::Sub,
                        lhs: Box::new(local("n")),
                        rhs: Box::new(lit_num(1.0)),
                    }],
                }),
            },
        }],
        actors: vec![actor],
        ..Program::default()
    };

    let vm = actor_wasm_runtime::vm::Vm::new(prog);

    // 1. Untaken $letlazy bindings (recursive function exceeding MAX_FN_STEPS, Fold, Derived)
    //    burn ZERO EvalBudget and never touch derived_cache!
    let untaken_expr = Expr::Let {
        bindings: vec![
            (
                "$letlazy_spin".into(),
                Expr::UserCall {
                    name: "spin".into(),
                    args: vec![lit_num(100_000.0)],
                },
            ),
            (
                "$letlazy_fold".into(),
                Expr::Fold {
                    items: Box::new(Expr::List(vec![lit_num(1.0), lit_num(2.0), lit_num(3.0)])),
                    initial: Box::new(lit_num(0.0)),
                    accumulator: "acc".into(),
                    binding: "x".into(),
                    body: Box::new(Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: Box::new(local("acc")),
                        rhs: Box::new(local("x")),
                    }),
                },
            ),
            (
                "$letlazy_derived".into(),
                Expr::Derived {
                    index: 0,
                    name: "expensive_derived".into(),
                },
            ),
        ],
        body: Box::new(Expr::If {
            cond: Box::new(lit_bool(false)),
            yes: Box::new(Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(local("$letlazy_spin")),
                rhs: Box::new(Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(local("$letlazy_fold")),
                    rhs: Box::new(local("$letlazy_derived")),
                }),
            }),
            no: Box::new(lit_num(77.0)),
        }),
    };

    let mut derived_cache = vec![None];
    let mut derived_visiting = vec![false];
    let mut budget = actor_wasm_runtime::vm::EvalBudget::default();
    let val = vm
        .eval_expr(
            0,
            &untaken_expr,
            &[],
            None,
            "",
            &mut derived_cache,
            &mut derived_visiting,
            &mut budget,
            0,
        )
        .expect("untaken $letlazy must succeed");
    assert_eq!(val, Value::Num(77.0));
    assert_eq!(budget.fn_steps, 0, "untaken $letlazy must burn 0 fn_steps");
    assert_eq!(
        budget.fold_steps, 0,
        "untaken $letlazy must burn 0 fold_steps"
    );
    assert_eq!(
        budget.derived_evals, 0,
        "untaken $letlazy must burn 0 derived_evals"
    );
    assert!(
        derived_cache[0].is_none(),
        "untaken $letlazy must not touch derived_cache"
    );

    // 2. Taken $letlazy read twice evaluates only once (memoized per Let frame).
    let memo_expr = Expr::Let {
        bindings: vec![(
            "$letlazy_once".into(),
            Expr::UserCall {
                name: "spin".into(),
                args: vec![lit_num(4.0)],
            },
        )],
        body: Box::new(Expr::Binary {
            op: BinaryOp::Add,
            lhs: Box::new(local("$letlazy_once")),
            rhs: Box::new(local("$letlazy_once")),
        }),
    };
    let mut budget2 = actor_wasm_runtime::vm::EvalBudget::default();
    let val2 = vm
        .eval_expr(
            0,
            &memo_expr,
            &[],
            None,
            "",
            &mut derived_cache,
            &mut derived_visiting,
            &mut budget2,
            0,
        )
        .expect("taken $letlazy must succeed");
    assert_eq!(val2, Value::Num(20.0));
    assert_eq!(
        budget2.fn_steps, 5,
        "memoized $letlazy must evaluate spin(4) once (5 steps), not twice (10 steps)"
    );
}

#[test]
fn counter_overflow_prechecks_prevent_partial_mutation_and_noop_invalidate_stays_clean() {
    // 1. ensure_scope_initialized leaves scope_generations & next_scope_gen untouched on overflow.
    let mut form_actor = empty_actor("forms");
    form_actor.scope_fields.push((
        1,
        vec![(
            "f".into(),
            Value::record(vec![
                ("draft".into(), Value::record(vec![])),
                ("baseline".into(), Value::record(vec![])),
                ("dirty_fields".into(), Value::record(vec![])),
                ("versions".into(), Value::record(vec![])),
            ]),
        )],
    ));
    let mut vm = actor_wasm_runtime::vm::Vm::new(Program {
        actors: vec![form_actor],
        ..Program::default()
    });
    vm.next_form_owner = u32::MAX;
    vm.ensure_scope_initialized(0, 1, "s/1");
    assert_eq!(vm.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    assert!(
        vm.actors[0].scope_generations.is_empty(),
        "scope_generations must remain unmutated on ensure_scope_initialized overflow"
    );
    assert_eq!(vm.actors[0].next_scope_gen, 1);

    // 2. prune_dead_scopes leaves scope_state & scope_generations untouched on actor.revision overflow.
    let mut vm2 = actor_wasm_runtime::vm::Vm::new(Program {
        actors: vec![empty_actor("scopes")],
        ..Program::default()
    });
    vm2.ensure_scope_mounted(0, "dead/1");
    vm2.actors[0].revision = u64::MAX;
    vm2.prune_dead_scopes(0, &actor_wasm_runtime::value::IndexedSet::new());
    assert_eq!(vm2.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    assert!(
        vm2.actors[0].scope_generations.contains_key("dead/1"),
        "dead scope must not be partially pruned when revision overflows"
    );

    // 3. Family append_resource pre-checks rt.root.revision before mutating member or emitting Fetch.
    let mut fam_actor = empty_actor("fam");
    fam_actor.resources.push(Resource {
        name: "feed".into(),
        operation: "list_feed".into(),
        op_kind: OP_QUERY,
        query: Some("list_feed".into()),
        argument: Expr::List(vec![Expr::Record(vec![("id".into(), lit_str("a"))])]),
        when: None,
        watch: None,
        ready: None,
        family: Some(FamilyOptions {
            key: "id".into(),
            max_instances: 4,
        }),
        cursor: Some(CursorOptions {
            revision: None,
            input: "cursor".into(),
            items: "items".into(),
            key: "id".into(),
            next: "next".into(),
            more: "more".into(),
            max_pages: 5,
            max_items: 50,
            max_bytes: 10_000,
        }),
        cache: None,
        data_parents: vec![],
    });
    fam_actor.resource_order.push("feed".into());
    fam_actor.actions.push(Action {
        name: "load_more".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::ResourceCommand {
            command: "append".into(),
            name: "feed".into(),
            key: Some(lit_str("a")),
        }],
    });
    fam_actor.actions.push(Action {
        name: "noop_invalidate".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Invalidate {
            query: "list_feed".into(),
            input: "inp".into(),
            result: "res".into(),
            predicate: lit_bool(false),
            targets: vec![],
        }],
    });
    let mut vm3 = actor_wasm_runtime::vm::Vm::new(Program {
        actors: vec![fam_actor],
        ..Program::default()
    });
    vm3.flush_all_resources();
    let effs = vm3.take_effects();
    assert_eq!(effs.len(), 1);
    let eff_id = match effs.into_iter().next().unwrap() {
        EffectIntent::Fetch { effect_id, .. } => effect_id,
        other => panic!("expected Fetch, got {other:?}"),
    };
    vm3.deliver_response(eff_id, r#"{"items":[{"id":"1"}],"next":"c2","more":true}"#)
        .expect("deliver page 1");
    let _ = vm3.take_effects();

    // P2-3: Stmt::Invalidate matching zero cells must NOT bump actor.revision.
    let rev_before_noop = vm3.actors[0].revision;
    vm3.dispatch_action(0, "noop_invalidate", vec![]);
    assert!(vm3.take_last_error().is_none());
    assert_eq!(
        vm3.actors[0].revision, rev_before_noop,
        "no-op Stmt::Invalidate must not bump actor.revision"
    );

    // Overflow rt.root.revision during family append_resource -> zero mutation!
    vm3.actors[0]
        .resources
        .get_mut("feed")
        .unwrap()
        .root
        .revision = u32::MAX;
    let gen_before = vm3.actors[0]
        .resources
        .get("feed")
        .unwrap()
        .members
        .get("a")
        .unwrap()
        .generation;
    let eff_id_before = vm3.next_effect_id;
    vm3.dispatch_action(0, "load_more", vec![]);
    assert_eq!(vm3.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    let member_a = vm3.actors[0]
        .resources
        .get("feed")
        .unwrap()
        .members
        .get("a")
        .unwrap();
    assert_eq!(
        member_a.generation, gen_before,
        "family member generation must remain unmutated on root.revision overflow"
    );
    assert!(
        !member_a.pending,
        "family member must not become pending on root.revision overflow"
    );
    assert_eq!(vm3.next_effect_id, eff_id_before);
    assert!(vm3.take_effects().is_empty());

    // 4. trigger_op_invalidations across 2 actors leaves actor 0 untouched if actor 1 overflows
    //    AND deliver_response short-circuits without resuming the suspended action!
    let mut a0 = empty_actor("a0");
    a0.resources.push(Resource {
        name: "r0".into(),
        operation: "q".into(),
        op_kind: OP_QUERY,
        query: Some("q".into()),
        argument: Expr::Record(vec![]),
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    a0.resource_order.push("r0".into());
    a0.state.push(("resumed".into(), Value::Bool(false)));
    a0.actions.push(Action {
        name: "mutate".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![
            Stmt::Await {
                settled: false,
                effect: OP_MUTATION,
                name: None,
                operation: "m".into(),
                argument: Expr::Record(vec![]),
            },
            Stmt::Set {
                scope: None,
                path: vec!["resumed".into()],
                value: lit_bool(true),
            },
        ],
    });

    let mut a1 = empty_actor("a1");
    a1.resources.push(Resource {
        name: "r1".into(),
        operation: "q".into(),
        op_kind: OP_QUERY,
        query: Some("q".into()),
        argument: Expr::Record(vec![]),
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    a1.resource_order.push("r1".into());

    let mut vm4 = actor_wasm_runtime::vm::Vm::new(Program {
        operations: vec![OperationSpec {
            name: "m".into(),
            kind: OP_MUTATION,
            invalidates: vec![(vec!["q".into()], None)],
            output_type: None,
            item_type: None,
        }],
        actors: vec![a0, a1],
        ..Program::default()
    });
    vm4.dispatch_action(0, "mutate", vec![]);
    let mut_eff = vm4.take_effects();
    let mut_id = match mut_eff.into_iter().next().unwrap() {
        EffectIntent::Fetch { effect_id, .. } => effect_id,
        other => panic!("expected Fetch, got {other:?}"),
    };
    vm4.actors[1].resources.get_mut("r1").unwrap().invalidation = u32::MAX;
    vm4.deliver_response(mut_id, "null").expect("deliver");
    assert_eq!(vm4.take_last_error().as_deref(), Some("COUNTER_OVERFLOW"));
    let r0 = vm4.actors[0].resources.get("r0").unwrap();
    assert_eq!(
        r0.invalidation, 0,
        "actor 0 resource invalidation must remain unmutated when actor 1 overflows"
    );
    assert!(
        !r0.force,
        "actor 0 resource force flag must remain false when actor 1 overflows"
    );
    assert_eq!(
        vm4.actors[0].state[0],
        Value::Bool(false),
        "suspended action must NOT resume after trigger_op_invalidations overflow"
    );
}
