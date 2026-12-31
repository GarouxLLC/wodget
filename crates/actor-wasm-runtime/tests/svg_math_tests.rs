use actor_wasm_runtime::{
    ir_bin::{
        Action, Actor, BinaryOp, CONC_QUEUE, DataStore, ERR_INVALID_TAG, ERR_RUNTIME, EventBinding,
        EventInput, EventPayload, Expr, FieldBinding, Interaction, MatchArm, MatchPattern, Node,
        OP_MUTATION, OperationSpec, PatchOp, Program, Stmt, StyleParam, WIR_VERSION_V6,
        decode_program, decode_response_frame,
        encode::{
            encode_deliver_error, encode_deliver_response, encode_event_input, encode_program,
            encode_program_v5,
        },
    },
    runtime::Runtime,
    value::Value,
    vdom::{VdomEngine, validate_dynamic_svg_attr},
    vm::Vm,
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
fn call(name: &str, args: Vec<Expr>) -> Expr {
    Expr::Call {
        name: name.to_owned(),
        args,
    }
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

fn single_actor_program(actor: Actor, style_params: Vec<StyleParam>) -> Program {
    Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params,
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    }
}

fn style_param(name: &str, unit: &str, min: f64, max: f64) -> StyleParam {
    StyleParam {
        name: name.to_owned(),
        unit: unit.to_owned(),
        min,
        max,
    }
}

fn eval_math(expr: Expr) -> Result<Value, String> {
    let mut vm = Vm::new(single_actor_program(empty_actor("math"), vec![]));
    vm.eval_expr_fresh(0, &expr, &[], None, "")
}

fn assert_num_approx(res: Result<Value, String>, expected: f64) {
    let val = res.expect("expected finite numeric result");
    let n = val.as_num().expect("expected Value::Num");
    assert!((n - expected).abs() < 1e-12, "expected {expected}, got {n}");
}

#[test]
fn pillar_d_all_16_math_builtins_and_round_preserved() {
    assert_num_approx(eval_math(call("abs", vec![lit_num(-4.5)])), 4.5);
    assert_num_approx(eval_math(call("abs", vec![lit_num(0.0)])), 0.0);
    assert_num_approx(eval_math(call("floor", vec![lit_num(2.9)])), 2.0);
    assert_num_approx(eval_math(call("floor", vec![lit_num(-2.1)])), -3.0);
    assert_num_approx(eval_math(call("ceil", vec![lit_num(2.1)])), 3.0);
    assert_num_approx(eval_math(call("ceil", vec![lit_num(-2.9)])), -2.0);
    assert_num_approx(
        eval_math(call("min", vec![lit_num(3.0), lit_num(-1.5)])),
        -1.5,
    );
    assert_num_approx(
        eval_math(call("max", vec![lit_num(3.0), lit_num(-1.5)])),
        3.0,
    );
    assert_num_approx(
        eval_math(call(
            "clamp",
            vec![lit_num(5.0), lit_num(0.0), lit_num(10.0)],
        )),
        5.0,
    );
    assert_num_approx(
        eval_math(call(
            "clamp",
            vec![lit_num(-5.0), lit_num(0.0), lit_num(10.0)],
        )),
        0.0,
    );
    assert_num_approx(
        eval_math(call(
            "clamp",
            vec![lit_num(15.0), lit_num(0.0), lit_num(10.0)],
        )),
        10.0,
    );
    assert_num_approx(
        eval_math(call(
            "clamp",
            vec![lit_num(99.0), lit_num(5.0), lit_num(5.0)],
        )),
        5.0,
    );
    assert_num_approx(eval_math(call("sqrt", vec![lit_num(0.0)])), 0.0);
    assert_num_approx(eval_math(call("sqrt", vec![lit_num(9.0)])), 3.0);
    assert_num_approx(
        eval_math(call("pow", vec![lit_num(2.0), lit_num(10.0)])),
        1024.0,
    );
    assert_num_approx(
        eval_math(call("pow", vec![lit_num(-2.0), lit_num(3.0)])),
        -8.0,
    );
    assert_num_approx(eval_math(call("log", vec![lit_num(1.0)])), 0.0);
    assert_num_approx(
        eval_math(call("log", vec![lit_num(std::f64::consts::E)])),
        1.0,
    );
    assert_num_approx(eval_math(call("log10", vec![lit_num(1000.0)])), 3.0);
    assert_num_approx(eval_math(call("exp", vec![lit_num(0.0)])), 1.0);
    assert_num_approx(
        eval_math(call("exp", vec![lit_num(1.0)])),
        std::f64::consts::E,
    );
    assert_num_approx(eval_math(call("sin", vec![lit_num(0.0)])), 0.0);
    assert_num_approx(
        eval_math(call("sin", vec![lit_num(std::f64::consts::FRAC_PI_2)])),
        1.0,
    );
    assert_num_approx(eval_math(call("cos", vec![lit_num(0.0)])), 1.0);
    assert_num_approx(eval_math(call("cos", vec![call("pi", vec![])])), -1.0);
    assert_num_approx(eval_math(call("tan", vec![lit_num(0.0)])), 0.0);
    assert_num_approx(
        eval_math(call("tan", vec![lit_num(std::f64::consts::FRAC_PI_4)])),
        1.0,
    );
    assert_num_approx(
        eval_math(call("atan2", vec![lit_num(1.0), lit_num(1.0)])),
        std::f64::consts::FRAC_PI_4,
    );
    assert_num_approx(
        eval_math(call("atan2", vec![lit_num(0.0), lit_num(-1.0)])),
        std::f64::consts::PI,
    );
    assert_num_approx(eval_math(call("pi", vec![])), std::f64::consts::PI);

    // Existing round(n) semantics preserved untouched.
    assert_num_approx(eval_math(call("round", vec![lit_num(2.5)])), 3.0);
    assert_num_approx(eval_math(call("round", vec![lit_num(-1.5)])), -1.0);
}

#[test]
fn pillar_d_math_domain_traps_on_invalid_domain_overflow_and_non_finite() {
    let domain_cases = vec![
        call("clamp", vec![lit_num(1.0), lit_num(5.0), lit_num(2.0)]),
        call("sqrt", vec![lit_num(-1.0)]),
        call("log", vec![lit_num(0.0)]),
        call("log", vec![lit_num(-4.0)]),
        call("log10", vec![lit_num(0.0)]),
        call("log10", vec![lit_num(-10.0)]),
        call("pow", vec![lit_num(1e308), lit_num(2.0)]),
        call("pow", vec![lit_num(-2.0), lit_num(0.5)]),
        call("pow", vec![lit_num(0.0), lit_num(-1.0)]),
        call("exp", vec![lit_num(1000.0)]),
        call("abs", vec![lit_num(f64::NAN)]),
        call("floor", vec![lit_num(f64::INFINITY)]),
        call("ceil", vec![lit_num(f64::NEG_INFINITY)]),
        call("min", vec![lit_num(1.0), lit_num(f64::NAN)]),
        call("max", vec![lit_num(f64::INFINITY), lit_num(1.0)]),
        call("sin", vec![lit_num(f64::INFINITY)]),
        call("cos", vec![lit_num(f64::NAN)]),
        call("tan", vec![lit_num(f64::NEG_INFINITY)]),
        call("atan2", vec![lit_num(f64::NAN), lit_num(1.0)]),
        call("pi", vec![lit_num(1.0)]),
        call("sqrt", vec![]),
        call("min", vec![lit_num(1.0)]),
    ];
    for expr in domain_cases {
        assert_eq!(eval_math(expr), Err("MATH_DOMAIN".to_owned()));
    }
}

#[test]
fn pillar_d_math_domain_trap_fails_closed_in_view_rendering() {
    let mut actor = empty_actor("chart");
    actor.state.push(("x".into(), Value::Num(9.0)));
    actor.actions.push(Action {
        name: "poison".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["x".into()],
            value: lit_num(-1.0),
        }],
    });
    actor.view.push(Node::Element {
        tag: "button".into(),
        attributes: vec![],
        binding: None,
        events: vec![(
            "click".into(),
            EventBinding {
                action: "poison".into(),
                arguments: vec![],
                policy: None,
                activation: None,
            },
        )],
        dynamic: vec![],
        children: vec![],
    });
    actor.view.push(Node::Element {
        tag: "svg".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![Node::Element {
            tag: "circle".into(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![("r".into(), call("sqrt", vec![state_expr(0, "x")]))],
            children: vec![],
        }],
    });

    let program = single_actor_program(actor, vec![]);
    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), 0);
    let mount_frame = decode_response_frame(rt.output()).unwrap();
    assert!(mount_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "r" && value == "3"
    )));
    let lid = mount_frame
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener { listener_id, .. } => Some(*listener_id),
            _ => None,
        })
        .unwrap();

    let ev_bytes = encode_event_input(&EventInput::DomEvent {
        listener_id: lid,
        payload: EventPayload::None { mods: 0 },
    });
    let ev_len = rt.set_input_bytes(&ev_bytes).unwrap();
    assert_eq!(rt.dispatch_event_from_input(ev_len), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("MATH_DOMAIN"));
    assert_eq!(rt.last_diagnostic(), 2);
    assert!(
        rt.output().is_empty(),
        "failed render must not emit any NaN/Infinity patch frame"
    );
}

#[test]
fn pillar_a_is_svg_tag_list_includes_new_elements_and_excludes_use() {
    let elem = |tag: &str, children: Vec<Node>| Node::Element {
        tag: tag.to_owned(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children,
    };

    let mut actor = empty_actor("svg_tags");
    actor.view = vec![
        elem(
            "svg",
            vec![
                elem(
                    "defs",
                    vec![
                        elem("linearGradient", vec![elem("stop", vec![])]),
                        elem("radialGradient", vec![elem("stop", vec![])]),
                        elem("clipPath", vec![elem("ellipse", vec![])]),
                        elem("marker", vec![elem("path", vec![])]),
                    ],
                ),
                elem(
                    "g",
                    vec![
                        elem("circle", vec![]),
                        elem("rect", vec![]),
                        elem("line", vec![]),
                        elem("polyline", vec![]),
                        elem("polygon", vec![]),
                        elem("text", vec![elem("tspan", vec![])]),
                        // Security cleanup: `use`, `foreignObject`, `filter`, `image` must NOT be SVG!
                        elem("use", vec![]),
                        elem("foreignObject", vec![]),
                        elem("filter", vec![]),
                        elem("image", vec![]),
                    ],
                ),
            ],
        ),
        // Outside <svg>, even a matching tag name is not SVG.
        elem("rect", vec![]),
    ];

    let program = single_actor_program(actor, vec![]);
    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), 0);
    let frame = decode_response_frame(rt.output()).unwrap();

    let created: Vec<(String, bool)> = frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::CreateElement { tag, is_svg, .. } => Some((tag.clone(), *is_svg)),
            _ => None,
        })
        .collect();

    for expected_svg in [
        "svg",
        "defs",
        "linearGradient",
        "radialGradient",
        "stop",
        "clipPath",
        "marker",
        "ellipse",
        "path",
        "g",
        "circle",
        "line",
        "polyline",
        "polygon",
        "text",
        "tspan",
    ] {
        assert!(
            created.iter().any(|(t, s)| t == expected_svg && *s),
            "expected {expected_svg} inside <svg> to have is_svg=true"
        );
    }

    // `rect` inside <svg> has is_svg=true, `rect` outside <svg> has is_svg=false.
    assert!(created.iter().any(|(t, s)| t == "rect" && *s));
    assert!(created.iter().any(|(t, s)| t == "rect" && !*s));

    // Security cleanup: `use` and disallowed tags must NEVER have is_svg=true.
    for rejected_svg in ["use", "foreignObject", "filter", "image"] {
        assert!(
            created.iter().all(|(t, s)| t != rejected_svg || !*s),
            "{rejected_svg} must NOT be created with is_svg=true"
        );
    }
}

#[test]
fn pillar_b2_actor_and_scope_id_scoping_and_url_ref_rewriting() {
    let make_svg_actor = |name: &str| {
        let mut actor = empty_actor(name);
        actor.state.push((
            "rows".into(),
            Value::list(vec![Value::Text("a-b".into()), Value::Text("a_b".into())]),
        ));
        actor.view = vec![
            Node::Element {
                tag: "label".into(),
                attributes: vec![("for".into(), "field".into())],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![],
            },
            Node::Element {
                tag: "input".into(),
                attributes: vec![
                    ("id".into(), "field".into()),
                    ("aria-labelledby".into(), "h1 h2".into()),
                    ("aria-describedby".into(), "desc".into()),
                ],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![],
            },
            Node::Element {
                tag: "svg".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![
                    Node::Element {
                        tag: "defs".into(),
                        attributes: vec![],
                        binding: None,
                        events: vec![],
                        dynamic: vec![],
                        children: vec![
                            Node::Element {
                                tag: "linearGradient".into(),
                                attributes: vec![("id".into(), "accent".into())],
                                binding: None,
                                events: vec![],
                                dynamic: vec![],
                                children: vec![],
                            },
                            Node::Element {
                                tag: "clipPath".into(),
                                attributes: vec![("id".into(), "plot_clip".into())],
                                binding: None,
                                events: vec![],
                                dynamic: vec![],
                                children: vec![],
                            },
                            Node::Element {
                                tag: "marker".into(),
                                attributes: vec![("id".into(), "arrow".into())],
                                binding: None,
                                events: vec![],
                                dynamic: vec![],
                                children: vec![],
                            },
                        ],
                    },
                    // Conditional `{#if}` shares parent ID scope so `url(#accent)` matches `<defs>`.
                    Node::If {
                        condition: lit_bool(true),
                        yes: vec![Node::Element {
                            tag: "rect".into(),
                            attributes: vec![
                                ("fill".into(), "url(#accent)".into()),
                                ("stroke".into(), "#112233".into()),
                                ("clip-path".into(), "url(#plot_clip)".into()),
                            ],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![],
                        }],
                        no: vec![],
                    },
                    Node::Element {
                        tag: "line".into(),
                        attributes: vec![
                            ("stroke".into(), "url(#accent)".into()),
                            ("marker-start".into(), "url(#arrow)".into()),
                            ("marker-mid".into(), "url(#arrow)".into()),
                            ("marker-end".into(), "url(#arrow)".into()),
                        ],
                        binding: None,
                        events: vec![],
                        dynamic: vec![],
                        children: vec![],
                    },
                    // `{#each}` rows isolate local IDs even when keys differ only by punctuation!
                    Node::Each {
                        items: state_expr(0, "rows"),
                        name: "row".into(),
                        key: local("row"),
                        children: vec![
                            Node::Element {
                                tag: "linearGradient".into(),
                                attributes: vec![("id".into(), "row_grad".into())],
                                binding: None,
                                events: vec![],
                                dynamic: vec![],
                                children: vec![],
                            },
                            Node::Element {
                                tag: "rect".into(),
                                attributes: vec![("fill".into(), "url(#row_grad)".into())],
                                binding: None,
                                events: vec![],
                                dynamic: vec![],
                                children: vec![],
                            },
                        ],
                    },
                ],
            },
        ];
        actor
    };

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![make_svg_actor("left"), make_svg_actor("right")],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 2);
    assert_eq!(rt.mount(), 0);
    let frame = decode_response_frame(rt.output()).unwrap();

    let attrs: Vec<(&str, &str)> = frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::SetAttr { name, value, .. } => Some((name.as_str(), value.as_str())),
            _ => None,
        })
        .collect();

    // Actor 0 vs Actor 1 root IDs and label/ARIA refs are isolated and deterministic.
    assert!(attrs.contains(&("id", "w-0--field")));
    assert!(attrs.contains(&("for", "w-0--field")));
    assert!(attrs.contains(&("aria-labelledby", "w-0--h1 w-0--h2")));
    assert!(attrs.contains(&("aria-describedby", "w-0--desc")));
    assert!(attrs.contains(&("id", "w-1--field")));
    assert!(attrs.contains(&("for", "w-1--field")));
    assert!(attrs.contains(&("aria-labelledby", "w-1--h1 w-1--h2")));

    // Actor 0 vs Actor 1 SVG `<defs>` IDs & static `url(#...)` refs match per actor!
    assert!(attrs.contains(&("id", "w-0--accent")));
    assert!(attrs.contains(&("fill", "url(#w-0--accent)")));
    assert!(attrs.contains(&("stroke", "url(#w-0--accent)")));
    assert!(attrs.contains(&("stroke", "#112233")));
    assert!(attrs.contains(&("id", "w-0--plot_clip")));
    assert!(attrs.contains(&("clip-path", "url(#w-0--plot_clip)")));
    assert!(attrs.contains(&("id", "w-0--arrow")));
    assert!(attrs.contains(&("marker-start", "url(#w-0--arrow)")));
    assert!(attrs.contains(&("marker-mid", "url(#w-0--arrow)")));
    assert!(attrs.contains(&("marker-end", "url(#w-0--arrow)")));

    assert!(attrs.contains(&("id", "w-1--accent")));
    assert!(attrs.contains(&("fill", "url(#w-1--accent)")));
    assert!(attrs.contains(&("clip-path", "url(#w-1--plot_clip)")));
    assert!(attrs.contains(&("marker-end", "url(#w-1--arrow)")));

    // `{#each}` rows with keys `"a-b"` and `"a_b"` get distinct, collision-free scoped IDs & refs!
    let row_grad_ids: Vec<&str> = attrs
        .iter()
        .filter(|(k, v)| *k == "id" && v.ends_with("-row_grad"))
        .map(|(_, v)| *v)
        .collect();
    assert_eq!(row_grad_ids.len(), 4); // 2 actors * 2 rows
    let unique: std::collections::BTreeSet<&str> = row_grad_ids.iter().copied().collect();
    assert_eq!(unique.len(), 4, "all 4 row gradient IDs must be distinct");
    for id in &row_grad_ids {
        let expected_ref = format!("url(#{id})");
        assert!(
            attrs
                .iter()
                .any(|(k, v)| *k == "fill" && *v == expected_ref),
            "missing matching fill {expected_ref}"
        );
    }
}

#[test]
fn pillar_b2_malformed_static_svg_url_rejected_fail_closed() {
    for bad_url in [
        "url(https://evil.example/g#a)",
        "url(/local.svg#a)",
        "url(#123bad)",
        "url('#accent')",
        "URL(#accent)",
    ] {
        let mut actor = empty_actor("bad_static_url");
        actor.view.push(Node::Element {
            tag: "svg".into(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Element {
                tag: "rect".into(),
                attributes: vec![("fill".into(), bad_url.to_owned())],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![],
            }],
        });
        let program = single_actor_program(actor, vec![]);
        let bytes = encode_program(&program);
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(&bytes).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        assert_eq!(rt.mount(), ERR_RUNTIME, "expected reject for {bad_url}");
        assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
        assert_eq!(rt.last_diagnostic(), 1);
        assert!(rt.output().is_empty());
    }
}

#[test]
fn pillar_b1_dynamic_svg_attr_validators_positive_and_negative() {
    // rx / ry: finite >= 0
    assert_eq!(
        validate_dynamic_svg_attr("rx", &Value::Num(0.0)),
        Ok("0".into())
    );
    assert_eq!(
        validate_dynamic_svg_attr("ry", &Value::Num(12.5)),
        Ok("12.5".into())
    );
    assert_eq!(
        validate_dynamic_svg_attr("rx", &Value::Num(-0.1)),
        Err("VALUE_REJECTED")
    );
    assert_eq!(
        validate_dynamic_svg_attr("ry", &Value::Num(f64::NAN)),
        Err("VALUE_REJECTED")
    );
    assert_eq!(
        validate_dynamic_svg_attr("rx", &Value::Text("10".into())),
        Err("VALUE_REJECTED")
    );

    // Signed finite numeric attributes
    for attr in [
        "dx",
        "dy",
        "stroke-dashoffset",
        "x1",
        "y1",
        "x2",
        "y2",
        "cx",
        "cy",
        "r",
        "fx",
        "fy",
    ] {
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Num(-12.5)),
            Ok("-12.5".into())
        );
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Num(f64::INFINITY)),
            Err("VALUE_REJECTED")
        );
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Num(f64::NAN)),
            Err("VALUE_REJECTED")
        );
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Null),
            Err("VALUE_REJECTED")
        );
    }

    // Unit-interval numeric attributes (0.0..=1.0)
    for attr in [
        "opacity",
        "fill-opacity",
        "stroke-opacity",
        "offset",
        "stop-opacity",
    ] {
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Num(0.0)),
            Ok("0".into())
        );
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Num(0.75)),
            Ok("0.75".into())
        );
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Num(1.0)),
            Ok("1".into())
        );
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Num(-0.01)),
            Err("VALUE_REJECTED")
        );
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Num(1.01)),
            Err("VALUE_REJECTED")
        );
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Num(f64::NAN)),
            Err("VALUE_REJECTED")
        );
    }

    // stroke-dasharray
    let dash32 = ["2"; 32].join(" ");
    let dash33 = ["2"; 33].join(" ");
    for ok in ["none", "4 2", "4, 2, 1.5", "0,0", dash32.as_str()] {
        assert!(
            validate_dynamic_svg_attr("stroke-dasharray", &Value::Text(ok.into())).is_ok(),
            "expected valid stroke-dasharray: {ok}"
        );
    }
    for bad in [
        "",
        "   ",
        " none ",
        "none ",
        " none",
        "-4 2",
        "4,,2",
        "4,",
        ",4",
        "4px 2px",
        "4; url(#x)",
        "NaN",
        dash33.as_str(),
    ] {
        assert_eq!(
            validate_dynamic_svg_attr("stroke-dasharray", &Value::Text(bad.into())),
            Err("VALUE_REJECTED"),
            "expected rejected stroke-dasharray: {bad}"
        );
    }

    // Closed enums: dominant-baseline, text-anchor, pointer-events
    for ok in [
        "auto",
        "middle",
        "central",
        "hanging",
        "alphabetic",
        "text-before-edge",
        "text-after-edge",
    ] {
        assert!(validate_dynamic_svg_attr("dominant-baseline", &Value::Text(ok.into())).is_ok());
    }
    assert_eq!(
        validate_dynamic_svg_attr("dominant-baseline", &Value::Text("baseline".into())),
        Err("VALUE_REJECTED")
    );

    for ok in ["start", "middle", "end"] {
        assert!(validate_dynamic_svg_attr("text-anchor", &Value::Text(ok.into())).is_ok());
    }
    assert_eq!(
        validate_dynamic_svg_attr("text-anchor", &Value::Text("center".into())),
        Err("VALUE_REJECTED")
    );

    for ok in ["none", "auto", "visiblePainted", "fill", "stroke", "all"] {
        assert!(validate_dynamic_svg_attr("pointer-events", &Value::Text(ok.into())).is_ok());
    }
    assert_eq!(
        validate_dynamic_svg_attr("pointer-events", &Value::Text("painted".into())),
        Err("VALUE_REJECTED")
    );

    // Dynamic fill / stroke / stop-color: strict local paint ONLY (MUST reject dynamic url(...) and named/system colors)
    for attr in ["fill", "stroke", "stop-color"] {
        for ok in [
            "none",
            "currentColor",
            "transparent",
            "#f0a",
            "#f0a8",
            "#112233",
            "#112233aa",
            "rgb(255, 0, 128)",
            "rgba(255, 0, 128, 0.5)",
            "rgb(100% 50% 0% / 50%)",
            "hsl(180deg, 50%, 40%)",
            "hsla(180, 50%, 40%, 0.75)",
            "hsl(120 60% 50% / 0.8)",
        ] {
            assert!(
                validate_dynamic_svg_attr(attr, &Value::Text(ok.into())).is_ok(),
                "expected valid {attr}={ok}"
            );
        }
        for bad in [
            "",
            "red",
            "steelblue",
            "Canvas",
            "Highlight",
            "url(#my_grad)",
            "URL(#my_grad)",
            "url(https://evil.example/g#a)",
            "red; background:url(https://evil.example)",
            "var(--accent)",
            "calc(1px)",
            "#12",
            "#12345",
            "#gggggg",
            "rgb(300, 0, 0)",
            "rgb(-1, 0, 0)",
            "rgba(0, 0, 0, 1.5)",
            "rgb(50%, 100, 0)",
            "hsl(400, 50%, 50%)",
            "hsl(120, 150%, 50%)",
            "hsl(120, 50, 50%)",
            "NaN",
            "Infinity",
        ] {
            assert_eq!(
                validate_dynamic_svg_attr(attr, &Value::Text(bad.into())),
                Err("VALUE_REJECTED"),
                "expected rejected {attr}={bad}"
            );
        }
    }

    // Dynamic clip-path & markers are strictly forbidden
    for attr in ["clip-path", "marker-start", "marker-mid", "marker-end"] {
        assert_eq!(
            validate_dynamic_svg_attr(attr, &Value::Text("url(#a)".into())),
            Err("VALUE_REJECTED")
        );
    }

    // transform: empty/whitespace OR 1..=8 ops from translate|rotate|scale|skewX|skewY|matrix (no ws before '(')
    let ops8 = ["translate(1, 2)"; 8].join(" ");
    let ops9 = ["translate(1, 2)"; 9].join(" ");
    for ok in [
        "",
        "   ",
        "translate(10, -20)",
        "translate(10)",
        "rotate(45)",
        "rotate(45, 100, 100)",
        "scale(2, 0.5)",
        "scale(-1)",
        "skewX(15)",
        "skewY(-10.5)",
        "matrix(1, 0, 0, 1, 10, 20)",
        "translate(10 20) rotate(30) scale(1.5)",
        ops8.as_str(),
    ] {
        assert!(
            validate_dynamic_svg_attr("transform", &Value::Text(ok.into())).is_ok(),
            "expected valid transform: {ok}"
        );
    }
    for bad in [
        "none",
        "translate (10)",
        "rotate\t(45)",
        "url(#x)",
        "var(--t)",
        "calc(10px)",
        "translateX(10)",
        "translate(NaN, 0)",
        "translate(Infinity, 0)",
        "translate(10px, 20px)",
        "translate(10, 20, 30)",
        "rotate(10, 20)",
        "matrix(1, 2, 3)",
        "translate(10,)",
        "translate(10, 20),",
        "translate(10, 20); url(#x)",
        ops9.as_str(),
    ] {
        assert_eq!(
            validate_dynamic_svg_attr("transform", &Value::Text(bad.into())),
            Err("VALUE_REJECTED"),
            "expected rejected transform: {bad}"
        );
    }

    // d: strict SVG path grammar
    for ok in [
        "",
        "M 0 0 L 100 50 Z",
        "M10-20L30.5.5z",
        "M 0 0 C 10,20 30,40 50,60",
        "M 0 0 S 10 20 30 40 Q 50 60 70 80 T 90 100",
        "M 0 0 H 50 V 50 H 0 Z",
        "M 0 0 A 50 50 0 1 0 100 0",
        "M0 0A50 50 0 10100 0",
        "M 0 0 10 20 30 40",
    ] {
        assert!(
            validate_dynamic_svg_attr("d", &Value::Text(ok.into())).is_ok(),
            "expected valid d: {ok}"
        );
    }
    for bad in [
        "10 20",
        "L 10 10",
        "l 10 10",
        "H 10",
        "Z",
        "M 10",
        "M 0 NaN",
        "M 0 Infinity",
        "M 0 0; url(#x)",
        "M 0 0 L 10 20,",
        "M,0 0",
        "M 0,,0",
        "M 0 0 A 50 50 0 2 0 100 0",
        "Z 10",
        "M 0 0 X 10 20",
    ] {
        assert_eq!(
            validate_dynamic_svg_attr("d", &Value::Text(bad.into())),
            Err("VALUE_REJECTED"),
            "expected rejected d: {bad}"
        );
    }

    // points: even number of finite coordinates
    for ok in ["", "0,0 10,20 30,40", "-5.5 10.25 1e2 -3e1"] {
        assert!(
            validate_dynamic_svg_attr("points", &Value::Text(ok.into())).is_ok(),
            "expected valid points: {ok}"
        );
    }
    for bad in [
        "0,0 10",
        "0,NaN",
        "0,Infinity",
        "0,0; url(#x)",
        "0,,0",
        "0,0,",
        ",0,0",
    ] {
        assert_eq!(
            validate_dynamic_svg_attr("points", &Value::Text(bad.into())),
            Err("VALUE_REJECTED"),
            "expected rejected points: {bad}"
        );
    }

    // viewBox: exactly 4 finite numbers with w >= 0 && h >= 0
    for ok in ["0 0 800 400", "-100 -100 200 200", "0, 0, 0, 0"] {
        assert!(
            validate_dynamic_svg_attr("viewBox", &Value::Text(ok.into())).is_ok(),
            "expected valid viewBox: {ok}"
        );
    }
    for bad in [
        "",
        "0 0 100",
        "0 0 100 200 300",
        "0 0 -100 200",
        "0 0 100 -200",
        "0 0 NaN 100",
        "0 0 100 Infinity",
        "0 0 100 200,",
        "0 0 100; url(#x)",
    ] {
        assert_eq!(
            validate_dynamic_svg_attr("viewBox", &Value::Text(bad.into())),
            Err("VALUE_REJECTED"),
            "expected rejected viewBox: {bad}"
        );
    }
}

#[test]
fn pillar_b1_dynamic_url_injection_fails_closed_at_runtime_and_preserves_dom() {
    let mut actor = empty_actor("svg_guard");
    actor
        .state
        .push(("fill_color".into(), Value::Text("#2563eb".into())));
    actor.actions.push(Action {
        name: "set_fill".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec!["c".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["fill_color".into()],
            value: local("c"),
        }],
    });
    actor.view = vec![
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "inject".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "set_fill".into(),
                    arguments: vec![lit_str("url(#my_grad)")],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![],
            children: vec![],
        },
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "recover".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "set_fill".into(),
                    arguments: vec![lit_str("rgb(16, 185, 129)")],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![],
            children: vec![],
        },
        Node::Element {
            tag: "svg".into(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Element {
                tag: "rect".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![("fill".into(), state_expr(0, "fill_color"))],
                children: vec![],
            }],
        },
    ];

    let program = single_actor_program(actor, vec![]);
    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), 0);
    let mount = decode_response_frame(rt.output()).unwrap();
    assert!(mount.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "fill" && value == "#2563eb"
    )));

    let find_lid = |scoped_id: &str| -> u32 {
        let nid = mount
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetAttr {
                    node_id,
                    name,
                    value,
                } if name == "id" && value == scoped_id => Some(*node_id),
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

    let inject_lid = find_lid("w-0--inject");
    let recover_lid = find_lid("w-0--recover");

    // Clicking inject sets dynamic fill to `url(#my_grad)` -> fails closed with VALUE_REJECTED!
    let ev_bad = encode_event_input(&EventInput::DomEvent {
        listener_id: inject_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let len_bad = rt.set_input_bytes(&ev_bad).unwrap();
    assert_eq!(rt.dispatch_event_from_input(len_bad), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
    assert!(rt.output().is_empty());

    // Subsequent valid update succeeds cleanly and diffs against preserved live tree!
    let ev_ok = encode_event_input(&EventInput::DomEvent {
        listener_id: recover_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let len_ok = rt.set_input_bytes(&ev_ok).unwrap();
    assert_eq!(rt.dispatch_event_from_input(len_ok), 0);
    let ok_frame = decode_response_frame(rt.output()).unwrap();
    assert!(ok_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "fill" && value == "rgb(16, 185, 129)"
    )));
}

#[test]
fn pillar_c2_signed_style_params_accepted_and_invalid_rejected() {
    let mut actor = empty_actor("tooltip");
    actor.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![
            ("style:--tip-x".into(), lit_num(-120.0)),
            ("style:--tip-y".into(), lit_num(-12.5)),
        ],
        children: vec![],
    });
    let program = single_actor_program(
        actor,
        vec![
            style_param("--tip-x", "px", -500.0, 500.0),
            style_param("--tip-y", "%", -100.0, 100.0),
        ],
    );
    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), 0);
    let frame = decode_response_frame(rt.output()).unwrap();
    assert!(frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. }
            if name == "style" && value == "--tip-x:-120px;--tip-y:-12.5%"
    )));

    // Non-finite (computed at runtime), out-of-range, and string injection values on style:--* fail closed!
    let inf_expr = Expr::Binary {
        op: BinaryOp::Mul,
        lhs: Box::new(lit_num(1e308)),
        rhs: Box::new(lit_num(10.0)),
    };
    let nan_expr = Expr::Binary {
        op: BinaryOp::Sub,
        lhs: Box::new(inf_expr.clone()),
        rhs: Box::new(inf_expr.clone()),
    };
    for bad_expr in [
        nan_expr,
        inf_expr,
        lit_num(-500.1),
        lit_num(500.1),
        lit_str("-120px; background:url(x)"),
    ] {
        let mut bad_actor = empty_actor("bad_style");
        bad_actor.view.push(Node::Element {
            tag: "div".into(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![("style:--tip-x".into(), bad_expr)],
            children: vec![],
        });
        let p = single_actor_program(bad_actor, vec![style_param("--tip-x", "px", -500.0, 500.0)]);
        let b = encode_program(&p);
        let mut r = Runtime::new();
        let l = r.set_input_bytes(&b).unwrap();
        assert_eq!(r.load_program_from_input(l), 1);
        assert_eq!(r.mount(), ERR_RUNTIME);
        assert_eq!(r.last_error(), Some("VALUE_REJECTED"));
    }
}

#[test]
fn fix1_style_params_enforce_per_param_min_max_and_reject_undeclared() {
    // 1. Negative on unsigned/fr parameter [0, 5] fails closed; 0 and 5 succeed.
    for (val, ok) in [
        (-0.001, false),
        (0.0, true),
        (2.5, true),
        (5.0, true),
        (5.001, false),
    ] {
        let mut actor = empty_actor("grid");
        actor.view.push(Node::Element {
            tag: "div".into(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![("style:--col".into(), lit_num(val))],
            children: vec![],
        });
        let p = single_actor_program(actor, vec![style_param("--col", "fr", 0.0, 5.0)]);
        let bytes = encode_program(&p);
        assert_eq!(decode_program(&bytes).unwrap(), p);
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(&bytes).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        if ok {
            assert_eq!(rt.mount(), 0, "expected {val}fr in [0, 5] to succeed");
            let frame = decode_response_frame(rt.output()).unwrap();
            assert!(frame.patches.iter().any(|p| matches!(
                p,
                PatchOp::SetAttr { name, value, .. } if name == "style" && value.starts_with("--col:") && value.ends_with("fr")
            )));
        } else {
            assert_eq!(
                rt.mount(),
                ERR_RUNTIME,
                "expected {val}fr outside [0, 5] to fail"
            );
            assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
            assert!(rt.output().is_empty());
        }
    }

    // 2. Undeclared `--var` must fail closed with VALUE_REJECTED (no fallback to "px").
    let mut undecl = empty_actor("undecl");
    undecl.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![("style:--secret".into(), lit_num(10.0))],
        children: vec![],
    });
    let p = single_actor_program(undecl, vec![style_param("--other", "px", 0.0, 100.0)]);
    let bytes = encode_program(&p);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));

    // 3. Corrupted WIR with min > max must be rejected at decode time.
    let bad_bounds = single_actor_program(
        empty_actor("bad_bounds"),
        vec![style_param("--bad", "px", 200.0, 100.0)],
    );
    let bad_bytes = encode_program(&bad_bounds);
    assert_eq!(decode_program(&bad_bytes), Err(ERR_INVALID_TAG));

    // 4. Backward compatibility: legacy WIR v5 decodes with default [0.0, 1_000_000] bounds.
    let v5_prog = single_actor_program(
        empty_actor("v5"),
        vec![style_param("--legacy", "px", 0.0, 1_000_000.0)],
    );
    let v5_bytes = encode_program_v5(&v5_prog);
    let decoded_v5 = decode_program(&v5_bytes).expect("decode legacy v5");
    assert_eq!(decoded_v5, v5_prog);
}

#[test]
fn fix2_math_domain_traps_in_execute_stmt_abort_subsequent_writes() {
    let cases: Vec<(&str, Vec<Stmt>)> = vec![
        (
            "set",
            vec![
                Stmt::Set {
                    scope: None,
                    path: vec!["x".into()],
                    value: call("sqrt", vec![lit_num(-1.0)]),
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["y".into()],
                    value: lit_num(99.0),
                },
            ],
        ),
        (
            "update",
            vec![
                Stmt::Update {
                    scope: None,
                    path: vec!["x".into()],
                    binding: "cur".into(),
                    current: state_expr(0, "x"),
                    value: call("log", vec![lit_num(0.0)]),
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["y".into()],
                    value: lit_num(99.0),
                },
            ],
        ),
        (
            "if",
            vec![
                Stmt::If {
                    cond: Expr::Binary {
                        op: BinaryOp::Gt,
                        lhs: Box::new(call("sqrt", vec![lit_num(-4.0)])),
                        rhs: Box::new(lit_num(0.0)),
                    },
                    yes: vec![Stmt::Set {
                        scope: None,
                        path: vec!["y".into()],
                        value: lit_num(1.0),
                    }],
                    no: vec![Stmt::Set {
                        scope: None,
                        path: vec!["y".into()],
                        value: lit_num(2.0),
                    }],
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["y".into()],
                    value: lit_num(99.0),
                },
            ],
        ),
        (
            "match",
            vec![
                Stmt::Match {
                    is_option: false,
                    value: call("sqrt", vec![lit_num(-9.0)]),
                    arms: vec![MatchArm {
                        pattern: MatchPattern::Default,
                        binding: None,
                        body: vec![Stmt::Set {
                            scope: None,
                            path: vec!["y".into()],
                            value: lit_num(55.0),
                        }],
                    }],
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["y".into()],
                    value: lit_num(99.0),
                },
            ],
        ),
        (
            "for",
            vec![
                Stmt::For {
                    binding: "i".into(),
                    items: Expr::List(vec![call("sqrt", vec![lit_num(-2.0)])]),
                    limit: 10,
                    body: vec![Stmt::Set {
                        scope: None,
                        path: vec!["y".into()],
                        value: lit_num(55.0),
                    }],
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["y".into()],
                    value: lit_num(99.0),
                },
            ],
        ),
        (
            "await",
            vec![
                Stmt::Await {
                    settled: false,
                    effect: 1,
                    name: Some("r".into()),
                    operation: "op".into(),
                    argument: call("sqrt", vec![lit_num(-3.0)]),
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["y".into()],
                    value: lit_num(99.0),
                },
            ],
        ),
        (
            "resource_command",
            vec![
                Stmt::ResourceCommand {
                    command: "refresh".into(),
                    name: "items".into(),
                    key: Some(call("sqrt", vec![lit_num(-5.0)])),
                },
                Stmt::Set {
                    scope: None,
                    path: vec!["y".into()],
                    value: lit_num(99.0),
                },
            ],
        ),
    ];

    for (label, trap_body) in cases {
        let mut actor = empty_actor("trap_stmt");
        actor.state.push(("x".into(), Value::Num(10.0)));
        actor.state.push(("y".into(), Value::Num(0.0)));
        actor.actions.push(Action {
            name: "trap".into(),
            scope: None,
            concurrency: 0,
            lifetime: 0,
            params: vec![],
            body: trap_body,
        });
        actor.actions.push(Action {
            name: "bump".into(),
            scope: None,
            concurrency: 0,
            lifetime: 0,
            params: vec![],
            body: vec![Stmt::Set {
                scope: None,
                path: vec!["x".into()],
                value: lit_num(42.0),
            }],
        });
        actor.view = vec![
            Node::Element {
                tag: "button".into(),
                attributes: vec![("id".into(), "trap_btn".into())],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "trap".into(),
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
                attributes: vec![("id".into(), "bump_btn".into())],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "bump".into(),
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
                    value: Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: Box::new(Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(state_expr(0, "x")),
                            rhs: Box::new(lit_str(",")),
                        }),
                        rhs: Box::new(state_expr(1, "y")),
                    },
                }],
            },
        ];

        let program = single_actor_program(actor, vec![]);
        let bytes = encode_program(&program);
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(&bytes).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        assert_eq!(rt.mount(), 0);
        let mount = decode_response_frame(rt.output()).unwrap();
        let find_lid = |scoped_id: &str| -> u32 {
            let nid = mount
                .patches
                .iter()
                .find_map(|p| match p {
                    PatchOp::SetAttr {
                        node_id,
                        name,
                        value,
                    } if name == "id" && value == scoped_id => Some(*node_id),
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

        let trap_lid = find_lid("w-0--trap_btn");
        let bump_lid = find_lid("w-0--bump_btn");

        let ev_trap = encode_event_input(&EventInput::DomEvent {
            listener_id: trap_lid,
            payload: EventPayload::None { mods: 0 },
        });
        let l1 = rt.set_input_bytes(&ev_trap).unwrap();
        assert_eq!(
            rt.dispatch_event_from_input(l1),
            ERR_RUNTIME,
            "stmt={label}: expected ERR_RUNTIME"
        );
        assert_eq!(
            rt.last_error(),
            Some("MATH_DOMAIN"),
            "stmt={label}: expected MATH_DOMAIN"
        );
        assert!(rt.output().is_empty());

        // Subsequent valid action proves x was still 10 and y was NEVER mutated to 99/1/2/55!
        let ev_bump = encode_event_input(&EventInput::DomEvent {
            listener_id: bump_lid,
            payload: EventPayload::None { mods: 0 },
        });
        let l2 = rt.set_input_bytes(&ev_bump).unwrap();
        assert_eq!(rt.dispatch_event_from_input(l2), 0);
        let ok_frame = decode_response_frame(rt.output()).unwrap();
        assert_eq!(
            ok_frame.telemetry.state_commits_total, 1,
            "stmt={label}: failed action must not have committed any state"
        );
        assert!(
            ok_frame
                .patches
                .iter()
                .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "42,0")),
            "stmt={label}: expected y to remain 0 after aborted trap, got {:?}",
            ok_frame.patches
        );
    }
}

#[test]
fn fix2_math_domain_traps_in_vdom_observe_policy_binding_and_host_ref() {
    let bad_math = || call("sqrt", vec![lit_num(-1.0)]);

    // 1. on:observe argument
    let mut a_obs = empty_actor("obs");
    a_obs.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![],
        binding: None,
        events: vec![(
            "observe".into(),
            EventBinding {
                action: "noop".into(),
                arguments: vec![bad_math()],
                policy: None,
                activation: None,
            },
        )],
        dynamic: vec![],
        children: vec![],
    });

    // 2. Render-time event policy expression
    let mut a_pol = empty_actor("pol");
    a_pol.view.push(Node::Element {
        tag: "button".into(),
        attributes: vec![],
        binding: None,
        events: vec![(
            "click".into(),
            EventBinding {
                action: "noop".into(),
                arguments: vec![],
                policy: Some((
                    Expr::Binary {
                        op: BinaryOp::Gt,
                        lhs: Box::new(bad_math()),
                        rhs: Box::new(lit_num(0.0)),
                    },
                    lit_bool(false),
                )),
                activation: None,
            },
        )],
        dynamic: vec![],
        children: vec![],
    });

    // 3. FieldBinding value expression
    let mut a_bind = empty_actor("bind");
    a_bind.view.push(Node::Element {
        tag: "input".into(),
        attributes: vec![],
        binding: Some(FieldBinding {
            scalar: None,
            property: "value".into(),
            path: vec!["x".into()],
            value: bad_math(),
        }),
        events: vec![],
        dynamic: vec![],
        children: vec![],
    });

    // 4. Node::Host reference expression
    let mut a_host = empty_actor("host");
    a_host.view.push(Node::Host {
        operation: "view_op".into(),
        argument: lit_str("ok"),
        event: Box::new(EventBinding {
            action: "noop".into(),
            arguments: vec![],
            policy: None,
            activation: None,
        }),
        reference: Some(Box::new(bad_math())),
        attributes: vec![],
    });

    for (label, actor) in [
        ("observe", a_obs),
        ("policy", a_pol),
        ("field_binding", a_bind),
        ("host_ref", a_host),
    ] {
        let p = single_actor_program(actor, vec![]);
        let bytes = encode_program(&p);
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(&bytes).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        assert_eq!(rt.mount(), ERR_RUNTIME, "{label}: expected ERR_RUNTIME");
        assert_eq!(
            rt.last_error(),
            Some("MATH_DOMAIN"),
            "{label}: expected MATH_DOMAIN"
        );
        assert!(rt.output().is_empty());
    }
}

#[test]
fn fix3_multi_actor_render_is_atomic_and_preserves_actor0_sync() {
    // Shared data store read by both Actor 0 and Actor 1.
    // Writing `mode = "bad"` dirties BOTH actors: Actor 0 renders `"updated-bad"` cleanly,
    // while Actor 1 traps on `sqrt(-1)`! Actor 0's live VDOM tree and dirty flag MUST NOT
    // be mutated/cleared so that once Actor 1 is fixed, Actor 0 still patches the browser DOM!
    let mut actor0 = empty_actor("left");
    actor0.reads = vec!["shared".into()];
    actor0.uses = vec!["write_mode".into()];
    actor0.actions.push(Action {
        name: "set_mode".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec!["m".into()],
        body: vec![Stmt::Invoke {
            capability: "write_mode".into(),
            store: "shared".into(),
            field: "mode".into(),
            argument: local("m"),
        }],
    });
    actor0.view = vec![
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "btn_bad".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "set_mode".into(),
                    arguments: vec![lit_str("bad")],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![],
            children: vec![],
        },
        Node::Element {
            tag: "span".into(),
            attributes: vec![("id".into(), "left_out".into())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: Expr::SrcData {
                    store: "shared".into(),
                    field: "mode".into(),
                },
            }],
        },
    ];

    let mut actor1 = empty_actor("right");
    actor1.reads = vec!["shared".into()];
    actor1.state.push(("bypass".into(), Value::Bool(false)));
    actor1.actions.push(Action {
        name: "fix_right".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["bypass".into()],
            value: lit_bool(true),
        }],
    });
    actor1.view = vec![
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "btn_fix".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "fix_right".into(),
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
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: Expr::If {
                    cond: Box::new(Expr::Binary {
                        op: BinaryOp::And,
                        lhs: Box::new(Expr::Binary {
                            op: BinaryOp::Eq,
                            lhs: Box::new(Expr::SrcData {
                                store: "shared".into(),
                                field: "mode".into(),
                            }),
                            rhs: Box::new(lit_str("bad")),
                        }),
                        rhs: Box::new(Expr::Unary {
                            op: actor_wasm_runtime::ir_bin::UnaryOp::Not,
                            val: Box::new(state_expr(0, "bypass")),
                        }),
                    }),
                    yes: Box::new(call("sqrt", vec![lit_num(-1.0)])),
                    no: Box::new(lit_str("ok")),
                },
            }],
        },
    ];

    let program = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![DataStore {
            name: "shared".into(),
            fields: vec![("mode".into(), Value::Text("initial".into()))],
        }],
        functions: vec![],
        actors: vec![actor0, actor1],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![("write_mode".into(), "shared".into(), "mode".into())],
        store_field_types: vec![],
    };

    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 2);
    assert_eq!(rt.mount(), 0);
    let mount = decode_response_frame(rt.output()).unwrap();

    let find_lid = |scoped_id: &str| -> u32 {
        let nid = mount
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetAttr {
                    node_id,
                    name,
                    value,
                } if name == "id" && value == scoped_id => Some(*node_id),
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

    let bad_lid = find_lid("w-0--btn_bad");
    let fix_lid = find_lid("w-1--btn_fix");

    // 1. Triggering `mode = "bad"` dirties Actor 0 and Actor 1; Actor 1 traps -> ERR_RUNTIME, empty output.
    //    Full transactional rollback restores BOTH Vm (`shared.mode = "initial"`) and VdomEngine!
    let ev1 = encode_event_input(&EventInput::DomEvent {
        listener_id: bad_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l1 = rt.set_input_bytes(&ev1).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l1), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("MATH_DOMAIN"));
    assert!(rt.output().is_empty());

    // 2. Fix Actor 1 (`bypass = true`). Because Event 1 rolled back `shared.mode = "bad"` cleanly,
    //    Actor 0 stays `"initial"` and MUST NOT leak `"bad"` on this unrelated event!
    let ev2 = encode_event_input(&EventInput::DomEvent {
        listener_id: fix_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l2 = rt.set_input_bytes(&ev2).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l2), 0);
    let frame2 = decode_response_frame(rt.output()).unwrap();
    assert!(
        !frame2
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "bad")),
        "rolled-back shared.mode must not leak onto next event, got {:?}",
        frame2.patches
    );

    // 3. Re-triggering `btn_bad` now that `bypass = true` succeeds atomically and emits `SetText("bad")`!
    let l3 = rt.set_input_bytes(&ev1).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l3), 0);
    let frame3 = decode_response_frame(rt.output()).unwrap();
    assert!(
        frame3
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "bad")),
        "Actor 0 must emit SetText(\"bad\") once Actor 1 bypass is active, got {:?}",
        frame3.patches
    );
}

#[test]
fn fix4_cross_bundle_prefix_and_sibling_each_fragment_id_isolation() {
    let mut actor = empty_actor("charts");
    actor
        .state
        .push(("keys".into(), Value::list(vec![Value::Text("1".into())])));
    actor.view = vec![Node::Element {
        tag: "svg".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![
            // Actor-level defs + sibling rect inside <g> must STILL share actor-level ID scope!
            Node::Element {
                tag: "defs".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![Node::Element {
                    tag: "linearGradient".into(),
                    attributes: vec![("id".into(), "shared_grad".into())],
                    binding: None,
                    events: vec![],
                    dynamic: vec![],
                    children: vec![],
                }],
            },
            Node::Element {
                tag: "g".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![
                    Node::Element {
                        tag: "rect".into(),
                        attributes: vec![("fill".into(), "url(#shared_grad)".into())],
                        binding: None,
                        events: vec![],
                        dynamic: vec![],
                        children: vec![],
                    },
                    // Sibling loop #1 with key "1"
                    Node::Each {
                        items: state_expr(0, "keys"),
                        name: "k".into(),
                        key: local("k"),
                        children: vec![
                            Node::Element {
                                tag: "linearGradient".into(),
                                attributes: vec![("id".into(), "row_g".into())],
                                binding: None,
                                events: vec![],
                                dynamic: vec![],
                                children: vec![],
                            },
                            Node::Element {
                                tag: "rect".into(),
                                attributes: vec![("fill".into(), "url(#row_g)".into())],
                                binding: None,
                                events: vec![],
                                dynamic: vec![],
                                children: vec![],
                            },
                        ],
                    },
                ],
            },
            // Sibling <g> with its own `{#each}` ALSO using key "1" -> MUST NOT collide with loop #1!
            Node::Element {
                tag: "g".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![Node::Each {
                    items: state_expr(0, "keys"),
                    name: "k".into(),
                    key: local("k"),
                    children: vec![
                        Node::Element {
                            tag: "linearGradient".into(),
                            attributes: vec![("id".into(), "row_g".into())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![],
                        },
                        Node::Element {
                            tag: "rect".into(),
                            attributes: vec![("fill".into(), "url(#row_g)".into())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![],
                        },
                    ],
                }],
            },
            // Sibling <g><Fragment> vs <g><Fragment> -> MUST NOT collide!
            Node::Element {
                tag: "g".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![Node::Fragment {
                    children: vec![
                        Node::Element {
                            tag: "linearGradient".into(),
                            attributes: vec![("id".into(), "frag_g".into())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![],
                        },
                        Node::Element {
                            tag: "rect".into(),
                            attributes: vec![("fill".into(), "url(#frag_g)".into())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![],
                        },
                    ],
                }],
            },
            Node::Element {
                tag: "g".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![Node::Fragment {
                    children: vec![
                        Node::Element {
                            tag: "linearGradient".into(),
                            attributes: vec![("id".into(), "frag_g".into())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![],
                        },
                        Node::Element {
                            tag: "rect".into(),
                            attributes: vec![("fill".into(), "url(#frag_g)".into())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![],
                        },
                    ],
                }],
            },
        ],
    }];

    let program = single_actor_program(actor, vec![]);
    let bytes = encode_program(&program);

    let mount_with_prefix = |prefix: &str| -> Vec<(String, String)> {
        let mut rt = Runtime::new();
        assert_eq!(rt.set_dom_prefix(prefix), 0);
        let len = rt.set_input_bytes(&bytes).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        assert_eq!(rt.mount(), 0);
        let frame = decode_response_frame(rt.output()).unwrap();
        frame
            .patches
            .into_iter()
            .filter_map(|p| match p {
                PatchOp::SetAttr { name, value, .. } => Some((name, value)),
                _ => None,
            })
            .collect()
    };

    // Invalid prefixes must be rejected cleanly.
    let mut bad_rt = Runtime::new();
    assert_eq!(bad_rt.set_dom_prefix("1bad"), ERR_INVALID_TAG);
    assert_eq!(bad_rt.set_dom_prefix("bad space"), ERR_INVALID_TAG);
    assert_eq!(bad_rt.set_dom_prefix(&"a".repeat(65)), ERR_INVALID_TAG);

    let attrs_a = mount_with_prefix("wm-a");
    let attrs_b = mount_with_prefix("wm-b");

    // 1. Actor-level shared gradient still matches across <defs> and <g><rect>!
    assert!(attrs_a.contains(&("id".into(), "wm-a-w-0--shared_grad".into())));
    assert!(attrs_a.contains(&("fill".into(), "url(#wm-a-w-0--shared_grad)".into())));
    assert!(attrs_b.contains(&("id".into(), "wm-b-w-0--shared_grad".into())));
    assert!(attrs_b.contains(&("fill".into(), "url(#wm-b-w-0--shared_grad)".into())));

    // 2. Sibling <g>{#each} loops with identical key "1" get distinct IDs & matching fills!
    let row_ids_a: Vec<&str> = attrs_a
        .iter()
        .filter(|(k, v)| k == "id" && v.ends_with("-row_g"))
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(row_ids_a.len(), 2);
    assert_ne!(
        row_ids_a[0], row_ids_a[1],
        "sibling {{#each}} loops must not collide"
    );
    for id in &row_ids_a {
        assert!(
            attrs_a
                .iter()
                .any(|(k, v)| k == "fill" && v == &format!("url(#{id})"))
        );
    }

    // 3. Sibling <g><Fragment> blocks get distinct IDs & matching fills!
    let frag_ids_a: Vec<&str> = attrs_a
        .iter()
        .filter(|(k, v)| k == "id" && v.ends_with("-frag_g"))
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(frag_ids_a.len(), 2);
    assert_ne!(
        frag_ids_a[0], frag_ids_a[1],
        "sibling Fragment blocks must not collide"
    );
    for id in &frag_ids_a {
        assert!(
            attrs_a
                .iter()
                .any(|(k, v)| k == "fill" && v == &format!("url(#{id})"))
        );
    }

    // 4. Cross-bundle isolation: zero overlap between ALL IDs of bundle A and bundle B!
    let all_ids_a: std::collections::BTreeSet<&str> = attrs_a
        .iter()
        .filter(|(k, _)| k == "id")
        .map(|(_, v)| v.as_str())
        .collect();
    let all_ids_b: std::collections::BTreeSet<&str> = attrs_b
        .iter()
        .filter(|(k, _)| k == "id")
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(all_ids_a.len(), 5);
    assert_eq!(all_ids_b.len(), 5);
    assert!(
        all_ids_a.is_disjoint(&all_ids_b),
        "two mounts with distinct prefixes must never share any DOM id"
    );
}

#[test]
fn fix5_static_svg_defense_in_depth_and_orphan_svg_tag_guard() {
    // 1. Static fill/stroke with leading-whitespace url(...) or disallowed paint rejects fail-closed.
    for (attr, bad_val) in [
        ("fill", " url(https://evil.example/g#a)"),
        ("fill", "  URL(#accent)"),
        ("fill", "Canvas"),
        ("stroke", "red"),
        ("stop-color", "Highlight"),
        ("stop-color", "url(#a)"),
        ("clip-path", "none"),
        ("clip-path", " url(#clip)"),
        ("marker-start", "bad"),
        ("marker-mid", "url(https://evil.example/m#a)"),
        ("marker-end", "none"),
    ] {
        let mut actor = empty_actor("static_bad");
        actor.view.push(Node::Element {
            tag: "svg".into(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Element {
                tag: "rect".into(),
                attributes: vec![(attr.into(), bad_val.into())],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![],
            }],
        });
        let p = single_actor_program(actor, vec![]);
        let b = encode_program(&p);
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(&b).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        assert_eq!(
            rt.mount(),
            ERR_RUNTIME,
            "expected static {attr}={bad_val:?} to fail closed"
        );
        assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
    }

    // 2. Orphan SVG tag NOT nested under <svg> still validates dynamic SVG attributes (defense-in-depth)!
    let mut orphan = empty_actor("orphan_svg");
    orphan.view.push(Node::Element {
        tag: "rect".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![("fill".into(), lit_str("url(#x)"))],
        children: vec![],
    });
    let p = single_actor_program(orphan, vec![]);
    let b = encode_program(&p);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&b).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
}

#[test]
fn fix6_signed_zero_parity_in_min_max_clamp() {
    let neg_zero = lit_num(-0.0);
    let pos_zero = lit_num(0.0);

    // min(-0.0, +0.0) == -0.0 and min(+0.0, -0.0) == -0.0
    for (a, b) in [
        (neg_zero.clone(), pos_zero.clone()),
        (pos_zero.clone(), neg_zero.clone()),
        (neg_zero.clone(), neg_zero.clone()),
    ] {
        let v = eval_math(call("min", vec![a.clone(), b.clone()])).unwrap();
        let n = v.as_num().unwrap();
        assert!(n == 0.0 && n.is_sign_negative(), "expected -0.0, got {n:?}");

        // Observable via atan2(min(-0.0, 0.0), -1.0) == -PI!
        let angle = eval_math(call("atan2", vec![call("min", vec![a, b]), lit_num(-1.0)])).unwrap();
        let rad = angle.as_num().unwrap();
        assert!(
            (rad + std::f64::consts::PI).abs() < 1e-12,
            "expected -PI, got {rad}"
        );
    }

    // max(-0.0, +0.0) == +0.0 and max(+0.0, -0.0) == +0.0
    for (a, b) in [
        (neg_zero.clone(), pos_zero.clone()),
        (pos_zero.clone(), neg_zero.clone()),
        (pos_zero.clone(), pos_zero.clone()),
    ] {
        let v = eval_math(call("max", vec![a.clone(), b.clone()])).unwrap();
        let n = v.as_num().unwrap();
        assert!(n == 0.0 && n.is_sign_positive(), "expected +0.0, got {n:?}");

        let angle = eval_math(call("atan2", vec![call("max", vec![a, b]), lit_num(-1.0)])).unwrap();
        let rad = angle.as_num().unwrap();
        assert!(
            (rad - std::f64::consts::PI).abs() < 1e-12,
            "expected +PI, got {rad}"
        );
    }

    // max(-0.0, -0.0) == -0.0
    let max_nn = eval_math(call("max", vec![neg_zero.clone(), neg_zero.clone()]))
        .unwrap()
        .as_num()
        .unwrap();
    assert!(max_nn == 0.0 && max_nn.is_sign_negative());

    // Equal non-zero negatives must not collapse to -0.0!
    assert_num_approx(
        eval_math(call("min", vec![lit_num(-5.0), lit_num(-5.0)])),
        -5.0,
    );
    assert_num_approx(
        eval_math(call("max", vec![lit_num(-5.0), lit_num(-5.0)])),
        -5.0,
    );

    // clamp matches Math.min(Math.max(x, lo), hi) signed-zero semantics:
    // clamp(-0.0, 0.0, 1.0) => +0.0
    let c1 = eval_math(call(
        "clamp",
        vec![neg_zero.clone(), pos_zero.clone(), lit_num(1.0)],
    ))
    .unwrap()
    .as_num()
    .unwrap();
    assert!(c1 == 0.0 && c1.is_sign_positive());

    // clamp(0.0, -1.0, -0.0) => -0.0
    let c2 = eval_math(call(
        "clamp",
        vec![pos_zero.clone(), lit_num(-1.0), neg_zero.clone()],
    ))
    .unwrap()
    .as_num()
    .unwrap();
    assert!(c2 == 0.0 && c2.is_sign_negative());

    // clamp(-0.0, -1.0, 1.0) => -0.0
    let c3 = eval_math(call("clamp", vec![neg_zero, lit_num(-1.0), lit_num(1.0)]))
        .unwrap()
        .as_num()
        .unwrap();
    assert!(c3 == 0.0 && c3.is_sign_negative());
}

fn find_listener_by_scoped_id(patches: &[PatchOp], scoped_id: &str) -> u32 {
    let nid = patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetAttr {
                node_id,
                name,
                value,
            } if name == "id" && value == scoped_id => Some(*node_id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing element with id {scoped_id}"));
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
        .unwrap_or_else(|| panic!("missing listener on element {scoped_id}"))
}

#[test]
fn r2_transactional_partial_state_rollback_no_deferred_leak() {
    // Action: `set x = 10; set y = sqrt(-1);`
    // Must roll back `x = 10` completely so neither the failed event nor any subsequent
    // valid event ever observes `x == 10`!
    let mut actor = empty_actor("txn_stmt");
    actor.state.push(("x".into(), Value::Num(1.0)));
    actor.state.push(("y".into(), Value::Num(2.0)));
    actor.state.push(("z".into(), Value::Num(0.0)));
    actor.actions.push(Action {
        name: "partial_trap".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![
            Stmt::Set {
                scope: None,
                path: vec!["x".into()],
                value: lit_num(10.0),
            },
            Stmt::Set {
                scope: None,
                path: vec!["y".into()],
                value: call("sqrt", vec![lit_num(-1.0)]),
            },
        ],
    });
    actor.actions.push(Action {
        name: "bump_z".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["z".into()],
            value: lit_num(5.0),
        }],
    });
    actor.view = vec![
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "trap_btn".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "partial_trap".into(),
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
            attributes: vec![("id".into(), "ok_btn".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "bump_z".into(),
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
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: Box::new(state_expr(0, "x")),
                        rhs: Box::new(lit_str(":")),
                    }),
                    rhs: Box::new(Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: Box::new(state_expr(1, "y")),
                        rhs: Box::new(Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(lit_str(":")),
                            rhs: Box::new(state_expr(2, "z")),
                        }),
                    }),
                },
            }],
        },
    ];

    let program = single_actor_program(actor, vec![]);
    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), 0);
    let mount = decode_response_frame(rt.output()).unwrap();
    let trap_lid = find_listener_by_scoped_id(&mount.patches, "w-0--trap_btn");
    let ok_lid = find_listener_by_scoped_id(&mount.patches, "w-0--ok_btn");

    // Trigger `set x = 10; set y = sqrt(-1);` -> ERR_RUNTIME + MATH_DOMAIN.
    let ev_trap = encode_event_input(&EventInput::DomEvent {
        listener_id: trap_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l1 = rt.set_input_bytes(&ev_trap).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l1), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("MATH_DOMAIN"));
    assert!(rt.output().is_empty());

    // Next valid event (`z = 5`) MUST render `"1:2:5"` (NOT `"10:2:5"`) and have `state_commits_total == 1`.
    let ev_ok = encode_event_input(&EventInput::DomEvent {
        listener_id: ok_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l2 = rt.set_input_bytes(&ev_ok).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l2), 0);
    let frame = decode_response_frame(rt.output()).unwrap();
    assert_eq!(frame.telemetry.state_commits_total, 1);
    assert_eq!(frame.telemetry.actions_total, 1);
    assert!(
        frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "1:2:5")),
        "x = 10 must have been rolled back; got {:?}",
        frame.patches
    );
}

#[test]
fn r2_transactional_observation_pass_trap_rolls_back_vdom_and_vm() {
    // Pass 0 renders a changed DOM node (`phase = 1`, creating a new span with `on:observe`),
    // then `drain_observations` runs `on_obs` which traps on `sqrt(-1)`.
    // BOTH the pass-0 VDOM commit AND `phase = 1` MUST be rolled back so no DOM/VDOM desync occurs!
    let mut actor = empty_actor("obs_txn");
    actor.state.push(("phase".into(), Value::Num(0.0)));
    actor.state.push(("ok".into(), Value::Num(0.0)));
    actor.actions.push(Action {
        name: "go_bad".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["phase".into()],
            value: lit_num(1.0),
        }],
    });
    actor.actions.push(Action {
        name: "obs_trap".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec!["v".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["ok".into()],
            value: call("sqrt", vec![lit_num(-1.0)]),
        }],
    });
    actor.actions.push(Action {
        name: "bump_ok".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["ok".into()],
            value: lit_num(7.0),
        }],
    });
    actor.view = vec![
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "bad_btn".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "go_bad".into(),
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
            attributes: vec![("id".into(), "ok_btn".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "bump_ok".into(),
                    arguments: vec![],
                    policy: None,
                    activation: None,
                },
            )],
            dynamic: vec![],
            children: vec![],
        },
        Node::If {
            condition: Expr::Binary {
                op: BinaryOp::Eq,
                lhs: Box::new(state_expr(0, "phase")),
                rhs: Box::new(lit_num(1.0)),
            },
            yes: vec![Node::Element {
                tag: "div".into(),
                attributes: vec![("id".into(), "observed".into())],
                binding: None,
                events: vec![(
                    "observe".into(),
                    EventBinding {
                        action: "obs_trap".into(),
                        arguments: vec![state_expr(0, "phase")],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![],
                children: vec![Node::Text {
                    value: lit_str("phase1"),
                }],
            }],
            no: vec![Node::Element {
                tag: "span".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![Node::Text {
                    value: state_expr(1, "ok"),
                }],
            }],
        },
    ];

    let program = single_actor_program(actor, vec![]);
    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), 0);
    let mount = decode_response_frame(rt.output()).unwrap();
    let initial_live_nodes = mount.telemetry.vdom_nodes_live;
    let bad_lid = find_listener_by_scoped_id(&mount.patches, "w-0--bad_btn");
    let ok_lid = find_listener_by_scoped_id(&mount.patches, "w-0--ok_btn");

    // Event 1 enters pass 0 (commits `div#observed`), then `drain_observations` traps on `obs_trap`!
    let ev1 = encode_event_input(&EventInput::DomEvent {
        listener_id: bad_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l1 = rt.set_input_bytes(&ev1).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l1), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("MATH_DOMAIN"));
    assert!(rt.output().is_empty());

    // Event 2 (`bump_ok`): VDOM and VM must still be on the `no` branch (`phase == 0`), so
    // `SetText("7")` is emitted cleanly and `live_node_count` matches initial mount!
    let ev2 = encode_event_input(&EventInput::DomEvent {
        listener_id: ok_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l2 = rt.set_input_bytes(&ev2).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l2), 0);
    let frame = decode_response_frame(rt.output()).unwrap();
    assert_eq!(frame.telemetry.vdom_nodes_live, initial_live_nodes);
    assert!(
        frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "7")),
        "VDOM must still be synced with pre-trap `no` branch; got {:?}",
        frame.patches
    );
}

#[test]
fn r2_transactional_poison_svg_and_queued_effect_rollback_no_wedge() {
    // Action sets invalid SVG `fill = "url(#bad)"` AND suspends on `Await` (queuing an effect).
    // When render fails with `VALUE_REJECTED`, BOTH the invalid fill AND the queued/pending effect
    // must be rolled back so the session is NOT wedged and no orphan effects leak!
    let mut actor = empty_actor("svg_effect_txn");
    actor
        .state
        .push(("fill_color".into(), Value::Text("#112233".into())));
    actor.state.push(("count".into(), Value::Num(0.0)));
    actor.actions.push(Action {
        name: "poison_with_effect".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![
            Stmt::Set {
                scope: None,
                path: vec!["fill_color".into()],
                value: lit_str("url(#bad)"),
            },
            Stmt::Await {
                settled: false,
                effect: OP_MUTATION,
                name: Some("res".into()),
                operation: "save".into(),
                argument: lit_str("payload"),
            },
        ],
    });
    actor.actions.push(Action {
        name: "inc".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["count".into()],
            value: lit_num(1.0),
        }],
    });
    actor.actions.push(Action {
        name: "fetch_then_poison".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![
            Stmt::Await {
                settled: false,
                effect: OP_MUTATION,
                name: Some("res".into()),
                operation: "save".into(),
                argument: lit_str("ok"),
            },
            Stmt::Set {
                scope: None,
                path: vec!["fill_color".into()],
                value: local("res"),
            },
        ],
    });
    actor.view = vec![
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "poison_btn".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "poison_with_effect".into(),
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
            attributes: vec![("id".into(), "inc_btn".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "inc".into(),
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
            attributes: vec![("id".into(), "fetch_btn".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "fetch_then_poison".into(),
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
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: state_expr(1, "count"),
            }],
        },
        Node::Element {
            tag: "svg".into(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Element {
                tag: "rect".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![("fill".into(), state_expr(0, "fill_color"))],
                children: vec![],
            }],
        },
    ];

    let mut program = single_actor_program(actor, vec![]);
    program.operations.push(OperationSpec {
        name: "save".into(),
        kind: OP_MUTATION,
        invalidates: vec![],
        output_type: None,
        item_type: None,
    });
    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), 0);
    let mount = decode_response_frame(rt.output()).unwrap();
    let poison_lid = find_listener_by_scoped_id(&mount.patches, "w-0--poison_btn");
    let inc_lid = find_listener_by_scoped_id(&mount.patches, "w-0--inc_btn");
    let fetch_lid = find_listener_by_scoped_id(&mount.patches, "w-0--fetch_btn");

    // 1. Dispatch `poison_with_effect`: queues fetch effect + sets invalid SVG fill -> fails with VALUE_REJECTED.
    let ev_poison = encode_event_input(&EventInput::DomEvent {
        listener_id: poison_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l1 = rt.set_input_bytes(&ev_poison).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l1), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
    assert!(rt.output().is_empty());

    // 2. Next valid event (`inc`) succeeds cleanly (not wedged!) and emits ZERO leaked effects (`active_effects == 0`).
    let ev_inc = encode_event_input(&EventInput::DomEvent {
        listener_id: inc_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l2 = rt.set_input_bytes(&ev_inc).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l2), 0);
    let frame_inc = decode_response_frame(rt.output()).unwrap();
    assert!(
        frame_inc.effects.is_empty(),
        "rolled-back effect must not leak"
    );
    assert_eq!(frame_inc.telemetry.active_effects, 0);
    assert!(
        frame_inc
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "1"))
    );

    // 3. Test `deliver_response_from_input` transactional rollback on poison SVG response:
    let ev_fetch = encode_event_input(&EventInput::DomEvent {
        listener_id: fetch_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l3 = rt.set_input_bytes(&ev_fetch).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l3), 0);
    let fetch_frame = decode_response_frame(rt.output()).unwrap();
    let eff_id = match fetch_frame.effects.first().expect("expected fetch effect") {
        actor_wasm_runtime::ir_bin::EffectIntent::Fetch { effect_id, .. } => *effect_id,
        other => panic!("unexpected effect: {other:?}"),
    };

    // Deliver poison response `"url(#bad)"` -> fails with VALUE_REJECTED and rolls back pending effect!
    let bad_resp = encode_deliver_response(eff_id, "\"url(#bad)\"");
    let l4 = rt.set_input_bytes(&bad_resp).unwrap();
    assert_eq!(rt.deliver_response_from_input(l4), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
    assert!(rt.output().is_empty());

    // Because `deliver_response` rolled back cleanly, the pending effect is still intact and
    // delivering a valid response `"#00ff00"` succeeds and updates the SVG fill!
    let good_resp = encode_deliver_response(eff_id, "\"#00ff00\"");
    let l5 = rt.set_input_bytes(&good_resp).unwrap();
    assert_eq!(rt.deliver_response_from_input(l5), 0);
    let good_frame = decode_response_frame(rt.output()).unwrap();
    assert_eq!(good_frame.telemetry.active_effects, 0);
    assert!(good_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "fill" && value == "#00ff00"
    )));
}

#[test]
fn r2_transactional_drag_drop_and_deliver_error_rollback() {
    let mut actor = empty_actor("drag_err_txn");
    actor.state.push(("x".into(), Value::Num(1.0)));
    actor.interactions.push(Interaction {
        name: "reorder".into(),
        accept: lit_bool(true),
        action: "drop_trap".into(),
    });
    actor.actions.push(Action {
        name: "drop_trap".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec!["src".into(), "dst".into()],
        body: vec![
            Stmt::Set {
                scope: None,
                path: vec!["x".into()],
                value: lit_num(99.0),
            },
            Stmt::Set {
                scope: None,
                path: vec!["x".into()],
                value: call("sqrt", vec![lit_num(-1.0)]),
            },
        ],
    });
    actor.actions.push(Action {
        name: "settled_await".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![
            Stmt::Await {
                settled: true,
                effect: OP_MUTATION,
                name: Some("out".into()),
                operation: "op".into(),
                argument: lit_str("a"),
            },
            Stmt::Set {
                scope: None,
                path: vec!["x".into()],
                value: lit_num(77.0),
            },
            Stmt::Set {
                scope: None,
                path: vec!["x".into()],
                value: call("sqrt", vec![lit_num(-2.0)]),
            },
        ],
    });
    actor.view = vec![
        Node::Element {
            tag: "div".into(),
            attributes: vec![("id".into(), "src".into())],
            binding: None,
            events: vec![],
            dynamic: vec![
                ("drag:source".into(), lit_str("reorder")),
                ("drag:key".into(), lit_str("k1")),
                ("drag:value".into(), lit_str("v1")),
            ],
            children: vec![],
        },
        Node::Element {
            tag: "div".into(),
            attributes: vec![("id".into(), "dst".into())],
            binding: None,
            events: vec![],
            dynamic: vec![
                ("drag:target".into(), lit_str("reorder")),
                ("drag:key".into(), lit_str("k2")),
                ("drag:value".into(), lit_str("v2")),
            ],
            children: vec![],
        },
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "await_btn".into())],
            binding: None,
            events: vec![(
                "click".into(),
                EventBinding {
                    action: "settled_await".into(),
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
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: state_expr(0, "x"),
            }],
        },
    ];

    let mut program = single_actor_program(actor, vec![]);
    program.operations.push(OperationSpec {
        name: "op".into(),
        kind: OP_MUTATION,
        invalidates: vec![],
        output_type: None,
        item_type: None,
    });
    let bytes = encode_program(&program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.mount(), 0);
    let mount = decode_response_frame(rt.output()).unwrap();
    let find_nid = |scoped_id: &str| {
        mount
            .patches
            .iter()
            .find_map(|p| match p {
                PatchOp::SetAttr {
                    node_id,
                    name,
                    value,
                } if name == "id" && value == scoped_id => Some(*node_id),
                _ => None,
            })
            .unwrap()
    };
    let src_nid = find_nid("w-0--src");
    let dst_nid = find_nid("w-0--dst");
    let await_lid = find_listener_by_scoped_id(&mount.patches, "w-0--await_btn");

    // 1. DragDrop traps -> rolls back `x = 99` to `1`.
    let ev_drop = encode_event_input(&EventInput::DragDrop {
        source_node_id: src_nid,
        target_node_id: dst_nid,
    });
    let l1 = rt.set_input_bytes(&ev_drop).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l1), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("MATH_DOMAIN"));

    // 2. Start settled await, then `deliver_error_from_input` and `cancel_effect` both trap & roll back!
    let ev_await = encode_event_input(&EventInput::DomEvent {
        listener_id: await_lid,
        payload: EventPayload::None { mods: 0 },
    });
    let l2 = rt.set_input_bytes(&ev_await).unwrap();
    assert_eq!(rt.dispatch_event_from_input(l2), 0);
    let f2 = decode_response_frame(rt.output()).unwrap();
    assert_eq!(f2.telemetry.state_commits_total, 0);
    let eff_id = match f2.effects.first().unwrap() {
        actor_wasm_runtime::ir_bin::EffectIntent::Fetch { effect_id, .. } => *effect_id,
        other => panic!("unexpected effect: {other:?}"),
    };

    let err_in = encode_deliver_error(eff_id, "network", "boom");
    let l3 = rt.set_input_bytes(&err_in).unwrap();
    assert_eq!(rt.deliver_error_from_input(l3), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("MATH_DOMAIN"));

    // Pending effect was rolled back so `cancel_effect` also runs against it, traps, and rolls back!
    assert_eq!(rt.cancel_effect(eff_id), ERR_RUNTIME);
    assert_eq!(rt.last_error(), Some("MATH_DOMAIN"));
}

#[test]
fn r2_vm_exec_emitted_halts_on_first_target_trap() {
    // Action `emit_two` emits target #1 (`bad_target`, which traps) and target #2 (`good_target`,
    // which writes `z = 99`). Target #2 MUST NEVER be dispatched after target #1 traps!
    let mut actor = empty_actor("emit_halt");
    actor.state.push(("z".into(), Value::Num(0.0)));
    actor.actions.push(Action {
        name: "emit_two".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec![],
        body: vec![
            Stmt::Emit {
                binding: "v".into(),
                target: Some("bad_target".into()),
                argument: lit_num(1.0),
                arguments: vec![local("v")],
            },
            Stmt::Emit {
                binding: "v".into(),
                target: Some("good_target".into()),
                argument: lit_num(2.0),
                arguments: vec![local("v")],
            },
        ],
    });
    actor.actions.push(Action {
        name: "bad_target".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec!["x".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["z".into()],
            value: call("sqrt", vec![lit_num(-1.0)]),
        }],
    });
    actor.actions.push(Action {
        name: "good_target".into(),
        scope: None,
        concurrency: 0,
        lifetime: 0,
        params: vec!["x".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["z".into()],
            value: lit_num(99.0),
        }],
    });

    let mut vm = Vm::new(single_actor_program(actor, vec![]));
    vm.dispatch_action(0, "emit_two", vec![]);
    assert_eq!(vm.last_error(), Some("MATH_DOMAIN"));
    assert_eq!(
        vm.actors[0].state[0],
        Value::Num(0.0),
        "second emitted target must not run after first target traps"
    );
}

#[test]
fn r2_vm_conc_queue_preserves_fifo_ordering() {
    // Action `queued_op` uses CONC_QUEUE: awaits `step`, then traps if `arg == -1`, else records `arg`.
    let mut actor = empty_actor("fifo_queue");
    actor.state.push(("log".into(), Value::Text(String::new())));
    actor.actions.push(Action {
        name: "queued_op".into(),
        scope: None,
        concurrency: CONC_QUEUE,
        lifetime: 0,
        params: vec!["n".into()],
        body: vec![
            Stmt::Await {
                settled: false,
                effect: OP_MUTATION,
                name: Some("r".into()),
                operation: "step".into(),
                argument: local("n"),
            },
            Stmt::If {
                cond: Expr::Binary {
                    op: BinaryOp::Lt,
                    lhs: Box::new(local("n")),
                    rhs: Box::new(lit_num(0.0)),
                },
                yes: vec![Stmt::Set {
                    scope: None,
                    path: vec!["log".into()],
                    value: call("sqrt", vec![local("n")]),
                }],
                no: vec![Stmt::Set {
                    scope: None,
                    path: vec!["log".into()],
                    value: Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: Box::new(state_expr(0, "log")),
                        rhs: Box::new(Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(local("n")),
                            rhs: Box::new(lit_str(",")),
                        }),
                    },
                }],
            },
        ],
    });

    let mut program = single_actor_program(actor, vec![]);
    program.operations.push(OperationSpec {
        name: "step".into(),
        kind: OP_MUTATION,
        invalidates: vec![],
        output_type: None,
        item_type: None,
    });
    let mut vm = Vm::new(program);

    // 1. Call 1 (-1) starts & suspends; Call 2 (20) queues.
    vm.dispatch_action(0, "queued_op", vec![Value::Num(-1.0)]);
    vm.dispatch_action(0, "queued_op", vec![Value::Num(20.0)]);
    let eff1 = match vm.take_effects().pop().unwrap() {
        actor_wasm_runtime::ir_bin::EffectIntent::Fetch { effect_id, .. } => effect_id,
        other => panic!("unexpected effect: {other:?}"),
    };

    // 2. Call 1 resumes and traps (`sqrt(-1)`): active_count drops to 0 while Call 2 stays in queue.
    vm.deliver_response(eff1, "true").unwrap();
    assert_eq!(vm.take_last_error().as_deref(), Some("MATH_DOMAIN"));
    assert_eq!(
        vm.actors[0].actions.get("queued_op").unwrap().active_count,
        0
    );
    assert_eq!(
        vm.actors[0].actions.get("queued_op").unwrap().queue.len(),
        1
    );

    // 3. Call 3 (30) arrives: MUST NOT jump ahead of Call 2 (20)!
    //    Call 3 is pushed behind Call 2, and Call 2 starts first (FIFO)!
    vm.dispatch_action(0, "queued_op", vec![Value::Num(30.0)]);
    let eff2 = match vm.take_effects().pop().unwrap() {
        actor_wasm_runtime::ir_bin::EffectIntent::Fetch {
            effect_id,
            body_json,
            ..
        } => {
            assert_eq!(body_json, "20", "Call 2 must run before Call 3 (FIFO)");
            effect_id
        }
        other => panic!("unexpected effect: {other:?}"),
    };

    // 4. Complete Call 2 -> automatically drains Call 3 (30)!
    vm.deliver_response(eff2, "true").unwrap();
    assert_eq!(vm.last_error(), None);
    let eff3 = match vm.take_effects().pop().unwrap() {
        actor_wasm_runtime::ir_bin::EffectIntent::Fetch {
            effect_id,
            body_json,
            ..
        } => {
            assert_eq!(body_json, "30", "Call 3 must run second (FIFO)");
            effect_id
        }
        other => panic!("unexpected effect: {other:?}"),
    };
    vm.deliver_response(eff3, "true").unwrap();
    assert_eq!(vm.last_error(), None);
    assert_eq!(vm.actors[0].state[0], Value::Text("20,30,".into()));
}

#[test]
fn r2_eval_event_policy_evaluates_before_composing_short_circuit() {
    let mut vm = Vm::new(single_actor_program(empty_actor("pol_comp"), vec![]));
    let trap_policy = (
        Expr::Binary {
            op: BinaryOp::Gt,
            lhs: Box::new(call("sqrt", vec![lit_num(-1.0)])),
            rhs: Box::new(lit_num(0.0)),
        },
        lit_bool(false),
    );
    // Even when `composing == true`, policy expressions MUST evaluate and trap on MATH_DOMAIN!
    assert_eq!(
        vm.eval_event_policy(0, &trap_policy, &[], &Value::Null, "", true),
        Err("MATH_DOMAIN".to_owned())
    );
    // Valid policy expressions return 0 flags when composing, and real flags when not composing.
    let valid_policy = (lit_bool(true), lit_bool(true));
    assert_eq!(
        vm.eval_event_policy(0, &valid_policy, &[], &Value::Null, "", true),
        Ok(0)
    );
    assert_ne!(
        vm.eval_event_policy(0, &valid_policy, &[], &Value::Null, "", false)
            .unwrap(),
        0
    );
}

#[test]
fn r2_crafted_wir_style_param_validation_legacy_v6_and_vdom_guards() {
    // 1. Crafted v7 WIR with malicious unit, bad names, reserved prefixes, negative `fr`, non-finite, or out-of-range bounds MUST fail decode with ERR_INVALID_TAG.
    let invalid_params = vec![
        style_param(
            "--x",
            "px;background-image:url(https://evil.example)",
            0.0,
            100.0,
        ),
        style_param("--x", "em", 0.0, 100.0),
        style_param("--x", "", 0.0, 100.0),
        style_param("--", "px", 0.0, 100.0),
        style_param("-x", "px", 0.0, 100.0),
        style_param("x", "px", 0.0, 100.0),
        style_param("--bad:name", "px", 0.0, 100.0),
        style_param("--bad name", "px", 0.0, 100.0),
        style_param("--lab-secret", "px", 0.0, 100.0),
        style_param("--ifc-tag", "px", 0.0, 100.0),
        style_param("--col", "fr", -1.0, 5.0),
        style_param("--x", "px", f64::NAN, 10.0),
        style_param("--x", "px", 0.0, f64::INFINITY),
        style_param("--x", "px", -1_000_001.0, 10.0),
        style_param("--x", "px", 0.0, 1_000_001.0),
        style_param("--x", "px", 10.0, 5.0),
    ];
    for sp in invalid_params {
        let p = single_actor_program(empty_actor("bad_sp"), vec![sp.clone()]);
        let bytes = encode_program(&p);
        assert_eq!(
            decode_program(&bytes),
            Err(ERR_INVALID_TAG),
            "expected crafted StyleParam {sp:?} to be rejected"
        );
    }

    // Crafted legacy v5 WIR with malicious unit or reserved name MUST also fail decode!
    for sp in [
        style_param("--x", "px;background:url(x)", 0.0, 1_000_000.0),
        style_param("--lab-x", "px", 0.0, 1_000_000.0),
        style_param("--ifc-x", "px", 0.0, 1_000_000.0),
    ] {
        let p = single_actor_program(empty_actor("bad_v5"), vec![sp.clone()]);
        let bytes = encode_program_v5(&p);
        assert_eq!(
            decode_program(&bytes),
            Err(ERR_INVALID_TAG),
            "expected crafted legacy v5 StyleParam {sp:?} to be rejected"
        );
    }

    // 2. Legacy WIR v6 decodes `style_params` with `min = 0.0` (NOT `-1_000_000.0`), rejecting negative values!
    let mut v6_actor = empty_actor("v6_style");
    v6_actor.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![("style:--gap".into(), lit_num(-5.0))],
        children: vec![],
    });
    let v6_prog =
        single_actor_program(v6_actor, vec![style_param("--gap", "px", 0.0, 1_000_000.0)]);
    let v5_bytes = encode_program_v5(&v6_prog);
    let mut v6_bytes = Vec::with_capacity(v5_bytes.len() + 1);
    v6_bytes.extend_from_slice(&v5_bytes[..4]);
    v6_bytes.extend_from_slice(&WIR_VERSION_V6.to_le_bytes());
    v6_bytes.push(0u8); // ValueProfile::Bounded
    v6_bytes.extend_from_slice(&v5_bytes[8..]);
    let decoded_v6 = decode_program(&v6_bytes).expect("decode legacy v6");
    assert_eq!(decoded_v6.style_params[0].min, 0.0);
    assert_eq!(decoded_v6.style_params[0].max, 1_000_000.0);
    let mut rt_v6 = Runtime::new();
    let l_v6 = rt_v6.set_input_bytes(&v6_bytes).unwrap();
    assert_eq!(rt_v6.load_program_from_input(l_v6), 1);
    assert_eq!(rt_v6.mount(), ERR_RUNTIME);
    assert_eq!(rt_v6.last_error(), Some("VALUE_REJECTED"));

    // 3. `vdom.rs` guards: dynamic `style`, `STYLE`, and non-`--` `style:*` rejected with VALUE_REJECTED.
    for attr in ["style", "STYLE", "style:color", "style:-x", "style:"] {
        let mut a = empty_actor("bad_dyn_style");
        a.view.push(Node::Element {
            tag: "div".into(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![(attr.into(), lit_str("background:url(x)"))],
            children: vec![],
        });
        let p = single_actor_program(a, vec![]);
        let b = encode_program(&p);
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(&b).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        assert_eq!(
            rt.mount(),
            ERR_RUNTIME,
            "expected dynamic attr {attr:?} to fail closed"
        );
        assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
    }

    // 4. Defense-in-depth in `vdom.rs`: negative `fr` value rejected even if `Program` bypassed decoder!
    let mut fr_actor = empty_actor("direct_fr");
    fr_actor.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![("style:--track".into(), lit_num(-1.0))],
        children: vec![],
    });
    let mut vm = Vm::new(single_actor_program(
        fr_actor,
        vec![style_param("--track", "fr", -10.0, 10.0)],
    ));
    let mut vdom = VdomEngine::new(1);
    assert_eq!(
        vdom.try_mount_all(&mut vm),
        Err("VALUE_REJECTED".to_owned())
    );
}

#[test]
fn r2_static_svg_multibyte_utf8_no_panic_and_paint_whitespace_parity() {
    // 1. Crafted static SVG `fill="éaé"` and `stroke="éaé"` MUST NOT panic on UTF-8 char boundary!
    for attr in ["fill", "stroke"] {
        for bad_utf8 in ["éaé", "  éaé", "éé", "日本語"] {
            let mut actor = empty_actor("utf8_svg");
            actor.view.push(Node::Element {
                tag: "svg".into(),
                attributes: vec![],
                binding: None,
                events: vec![],
                dynamic: vec![],
                children: vec![Node::Element {
                    tag: "rect".into(),
                    attributes: vec![(attr.into(), bad_utf8.into())],
                    binding: None,
                    events: vec![],
                    dynamic: vec![],
                    children: vec![],
                }],
            });
            let p = single_actor_program(actor, vec![]);
            let b = encode_program(&p);
            let mut rt = Runtime::new();
            let len = rt.set_input_bytes(&b).unwrap();
            assert_eq!(rt.load_program_from_input(len), 1);
            assert_eq!(
                rt.mount(),
                ERR_RUNTIME,
                "expected static {attr}={bad_utf8:?} to fail closed without panic"
            );
            assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
        }
    }

    // 2. Exact SVG `paint()` whitespace parity: NBSP (`\u{00a0}`) and form-feed (`\x0c`) MUST be rejected,
    //    while ASCII `[' ', '\t', '\r', '\n']` remain accepted.
    for attr in ["fill", "stroke", "stop-color"] {
        for bad in [
            "rgb(255,\u{00a0}0,0)",
            "rgb(255, 0,\u{00a0}0)",
            "rgb(\u{00a0}255, 0, 0)",
            "rgb(255,\x0c0,0)",
            "rgb(255\x0c0 0)",
            "rgb(255 0 0 /\x0c0.5)",
            "hsl(120\x0c50% 50%)",
            "hsl(120,\u{00a0}50%, 50%)",
            "rgba(255, 0, 0,\x0c0.5)",
        ] {
            assert_eq!(
                validate_dynamic_svg_attr(attr, &Value::Text(bad.into())),
                Err("VALUE_REJECTED"),
                "expected {attr}={bad:?} to be rejected"
            );
        }
        for ok in [
            "rgb(\t255,\n 0,\r 128)",
            "rgb(100%\t50%\n0%\r/\t50%)",
            "hsl(180\t50%\n40% / 0.5)",
        ] {
            assert!(
                validate_dynamic_svg_attr(attr, &Value::Text(ok.into())).is_ok(),
                "expected {attr}={ok:?} to be accepted"
            );
        }
    }
}

#[test]
fn r3_letlazy_propagates_math_domain_on_taken_branch_and_stays_silent_when_untaken() {
    let build_prog = |flag: bool| {
        let mut actor = empty_actor("letlazy_math");
        actor.view.push(Node::Element {
            tag: "span".into(),
            attributes: vec![],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: Expr::Let {
                    bindings: vec![(
                        "$letlazy0_x".into(),
                        Expr::Call {
                            name: "sqrt".into(),
                            args: vec![Expr::Literal(Value::Num(-1.0))],
                        },
                    )],
                    body: Box::new(Expr::If {
                        cond: Box::new(Expr::Literal(Value::Bool(flag))),
                        yes: Box::new(Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: Box::new(Expr::SrcLocal {
                                name: "$letlazy0_x".into(),
                            }),
                            rhs: Box::new(Expr::SrcLocal {
                                name: "$letlazy0_x".into(),
                            }),
                        }),
                        no: Box::new(lit_str("off")),
                    }),
                },
            }],
        });
        single_actor_program(actor, vec![])
    };

    // Untaken branch: `$letlazy0_x` is never read -> mounts cleanly with `"off"`.
    let untaken_bytes = encode_program(&build_prog(false));
    let mut rt_ok = Runtime::new();
    let l_ok = rt_ok.set_input_bytes(&untaken_bytes).unwrap();
    assert_eq!(rt_ok.load_program_from_input(l_ok), 1);
    assert_eq!(rt_ok.mount(), 0);
    let frame = decode_response_frame(rt_ok.output()).unwrap();
    assert!(
        frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::CreateText { text, .. } if text == "off")),
        "expected untaken branch text 'off', got {:?}",
        frame.patches
    );

    // Taken branch: `$letlazy0_x` is read -> MUST trap with `ERR_RUNTIME` / `MATH_DOMAIN`.
    let taken_bytes = encode_program(&build_prog(true));
    let mut rt_err = Runtime::new();
    let l_err = rt_err.set_input_bytes(&taken_bytes).unwrap();
    assert_eq!(rt_err.load_program_from_input(l_err), 1);
    assert_eq!(rt_err.mount(), ERR_RUNTIME);
    assert_eq!(rt_err.last_error(), Some("MATH_DOMAIN"));
}

#[test]
fn r3_set_dom_prefix_rejects_post_mount_mutation() {
    let mut actor = empty_actor("prefix_guard");
    actor.view.push(Node::Element {
        tag: "div".into(),
        attributes: vec![("id".into(), "box".into())],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![],
    });
    let bytes = encode_program(&single_actor_program(actor, vec![]));
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.set_dom_prefix("m1"), 0);
    assert_eq!(rt.mount(), 0);
    assert_eq!(rt.set_dom_prefix("m2"), ERR_INVALID_TAG);
}

#[test]
fn r3_static_style_and_style_prefix_attributes_fail_closed() {
    for attr in ["style", "STYLE", "style:color", "style:--w", "STYLE:--w"] {
        let mut actor = empty_actor("static_style_guard");
        actor.view.push(Node::Element {
            tag: "div".into(),
            attributes: vec![(attr.into(), "color:red".into())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![],
        });
        let bytes = encode_program(&single_actor_program(actor, vec![]));
        let mut rt = Runtime::new();
        let len = rt.set_input_bytes(&bytes).unwrap();
        assert_eq!(rt.load_program_from_input(len), 1);
        assert_eq!(
            rt.mount(),
            ERR_RUNTIME,
            "expected static {attr:?} to fail closed"
        );
        assert_eq!(rt.last_error(), Some("VALUE_REJECTED"));
    }
}
