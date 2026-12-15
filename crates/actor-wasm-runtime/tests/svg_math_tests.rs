use actor_wasm_runtime::{
    ir_bin::{
        Action, Actor, BinaryOp, ERR_RUNTIME, EventBinding, EventInput, EventPayload, Expr, Node,
        PatchOp, Program, Stmt, decode_response_frame,
        encode::{encode_event_input, encode_program},
    },
    runtime::Runtime,
    value::Value,
    vdom::validate_dynamic_svg_attr,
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
    }
}

fn single_actor_program(actor: Actor, style_params: Vec<(String, String)>) -> Program {
    Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params,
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

    // Dynamic fill / stroke / stop-color: strict local paint ONLY (MUST reject dynamic url(...))
    for attr in ["fill", "stroke", "stop-color"] {
        for ok in [
            "none",
            "currentColor",
            "transparent",
            "steelblue",
            "#f0a",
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

    // transform: <= 8 ops from translate|rotate|scale|skewX|skewY|matrix
    let ops8 = ["translate(1, 2)"; 8].join(" ");
    let ops9 = ["translate(1, 2)"; 9].join(" ");
    for ok in [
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
        "",
        "   ",
        "none",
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
            ("--tip-x".into(), "px".into()),
            ("--tip-y".into(), "%".into()),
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
        lit_num(-1_000_001.0),
        lit_num(1_000_001.0),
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
        let p = single_actor_program(bad_actor, vec![("--tip-x".into(), "px".into())]);
        let b = encode_program(&p);
        let mut r = Runtime::new();
        let l = r.set_input_bytes(&b).unwrap();
        assert_eq!(r.load_program_from_input(l), 1);
        assert_eq!(r.mount(), ERR_RUNTIME);
        assert_eq!(r.last_error(), Some("VALUE_REJECTED"));
    }
}
