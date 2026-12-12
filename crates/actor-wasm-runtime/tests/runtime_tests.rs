use actor_wasm_runtime::{
    ir_bin::{
        ABI_VERSION, Action, Actor, BinaryOp, CONC_DROP, CursorOptions, DataStore, ERR_BAD_MAGIC,
        ERR_INVALID_TAG, ERR_TRAILING_BYTES, ERR_TRUNCATED, EffectIntent, EventBinding, EventInput,
        EventPayload, Expr, FamilyOptions, FieldBinding, Function, Interaction, LIFE_ACTOR,
        MatchArm, MatchPattern, Node, OP_MUTATION, OP_QUERY, OperationSpec, POLICY_INPUT_BINDING,
        POLICY_PREVENT_DEFAULT, POLICY_STOP_PROPAGATION, POLICY_SUBMIT, PatchOp, Program,
        PropValue, Resource, ResponseFrame, Stmt, decode_program, decode_response_frame,
        encode::{
            encode_deliver_error, encode_deliver_response, encode_event_input, encode_program,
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
    let bytes = encode_event_input(&event);
    let len = rt.set_input_bytes(&bytes).expect("set input");
    assert_eq!(rt.dispatch_event_from_input(len), 0);
    decode_response_frame(rt.output()).expect("decode event frame")
}

fn deliver_ok(rt: &mut Runtime, effect_id: u32, json: &str) -> ResponseFrame {
    let bytes = encode_deliver_response(effect_id, json);
    let len = rt.set_input_bytes(&bytes).expect("set input");
    assert_eq!(rt.deliver_response_from_input(len), 0);
    decode_response_frame(rt.output()).expect("decode deliver frame")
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
        Value::List(vec![
            Value::Record(vec![
                ("id".into(), Value::Text("b".into())),
                ("n".into(), Value::Num(20.0)),
            ]),
            Value::Record(vec![
                ("id".into(), Value::Text("a".into())),
                ("n".into(), Value::Num(10.0)),
            ]),
            Value::Record(vec![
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
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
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
        Value::List(vec![Value::Text("new".into()), Value::Text("won".into())]),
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
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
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
        Value::List(vec![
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
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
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
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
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
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
    };
    let bytes = encode_program(&program);
    let ptr = actor_wasm_runtime::actor_input_ptr(bytes.len() as u32);
    assert_ne!(ptr, 0);
    // Write via safe Runtime test path isn't needed for smoke; test dispose cleanly.
    assert_eq!(actor_wasm_runtime::actor_dispose(), 0);
}
