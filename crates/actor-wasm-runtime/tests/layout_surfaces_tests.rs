use actor_wasm_runtime::{
    actor_capabilities_flags, actor_dispose, actor_hydrate, actor_hydrate_prepare, actor_input_ptr,
    actor_load_program, actor_mount, actor_mount_ssr, actor_output_len, actor_output_ptr,
    ir_bin::{
        Action, Actor, BIND_ELEMENT, BIND_EMPTY_TEXT, BIND_SVG, BIND_TEXT, BinaryOp, CAP_HYDRATE,
        CAP_ISOLATED_BIND, CAP_NEEDS_WIR, CAP_SSR_HTML, CONC_DROP, DataStore, ERR_BAD_MAGIC,
        ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED, ERR_TRAILING_BYTES, ERR_TRUNCATED, EffectIntent,
        EventBinding, EventInput, EventPayload, Expr, Interaction, LIFE_ACTOR, MAX_ACTOR_SURFACES,
        Node, OP_BIND_ROOT, OP_BIND_SLOT_ROOT, OP_MOUNT_ROOT, OP_MOUNT_SLOT_ROOT, OP_QUERY,
        OperationSpec, PatchOp, Program, Resource, ResponseFrame, SsrContext, Stmt, TelemetryStats,
        WIR_CAP_TABLE_VERSION, WIR_FORMATTING_VERSION, WIR_LAYOUT_VERSION, WIR_MAGIC, WIR_VERSION,
        decode_program, decode_response_frame, decode_ssr_frame,
        encode::{
            encode_deliver_response, encode_event_input, encode_program, encode_program_v3,
            encode_program_v4, encode_program_v5, encode_program_v11, encode_response_frame,
        },
    },
    runtime::Runtime,
    ssr::is_void_element,
    value::{Value, ValueProfile},
    vdom::FIRST_VDOM_NODE_ID,
};
use std::collections::BTreeMap;

fn lit_str(s: &str) -> Expr {
    Expr::Literal(Value::Text(s.to_owned()))
}

fn lit_num(n: f64) -> Expr {
    Expr::Literal(Value::Num(n))
}

fn state_expr(index: u32, name: &str) -> Expr {
    Expr::SrcState {
        scope: None,
        index,
        name: name.to_owned(),
    }
}

fn scoped_state_expr(scope: u32, index: u32, name: &str) -> Expr {
    Expr::SrcState {
        scope: Some(scope),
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

fn elem(tag: &str, children: Vec<Node>) -> Node {
    Node::Element {
        tag: tag.to_owned(),
        attributes: vec![],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children,
    }
}

fn text_node(expr: Expr) -> Node {
    Node::Text { value: expr }
}

fn load_runtime(program: &Program) -> Runtime {
    let bytes = encode_program(program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).expect("set program bytes");
    assert_eq!(rt.load_program_from_input(len), program.actors.len() as i32);
    rt
}

fn dispatch(rt: &mut Runtime, event: EventInput) -> ResponseFrame {
    let bytes = encode_event_input(&event);
    let len = rt.set_input_bytes(&bytes).expect("set event bytes");
    let rc = rt.dispatch_event_from_input(len);
    assert!(rc >= 0, "dispatch failed with rc={rc}");
    decode_response_frame(rt.output()).expect("decode event frame")
}

fn deliver_ok(rt: &mut Runtime, effect_id: u32, json: &str) -> ResponseFrame {
    let bytes = encode_deliver_response(effect_id, json);
    let len = rt.set_input_bytes(&bytes).expect("set deliver bytes");
    assert_eq!(rt.deliver_response_from_input(len), 0);
    decode_response_frame(rt.output()).expect("decode deliver frame")
}

// Minimal HTML fragment parser for verifying hydration BindSlotRoot + BindNode parity.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ParsedDom {
    Element {
        tag: String,
        children: Vec<ParsedDom>,
    },
    Text(String),
    Comment(String),
}

fn parse_html_fragment(html: &str) -> Vec<ParsedDom> {
    let mut pos = 0usize;
    parse_html_children(html, &mut pos, None)
}

fn parse_html_children(html: &str, pos: &mut usize, stop_tag: Option<&str>) -> Vec<ParsedDom> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    while *pos < bytes.len() {
        if html[*pos..].starts_with("<!--") {
            let start = *pos + 4;
            let end_rel = html[start..].find("-->").expect("unclosed comment");
            let body = html[start..start + end_rel].to_owned();
            *pos = start + end_rel + 3;
            out.push(ParsedDom::Comment(body));
            continue;
        }
        if html[*pos..].starts_with("</") {
            let start = *pos + 2;
            let end_rel = html[start..].find('>').expect("unclosed closing tag");
            let close_tag = html[start..start + end_rel].trim();
            assert!(stop_tag.is_some_and(|st| st.eq_ignore_ascii_case(close_tag)));
            *pos = start + end_rel + 1;
            return out;
        }
        if bytes[*pos] == b'<' {
            let start = *pos + 1;
            let mut cursor = start;
            while cursor < bytes.len() && !matches!(bytes[cursor], b' ' | b'>' | b'/' | b'\t') {
                cursor += 1;
            }
            let tag = html[start..cursor].to_owned();
            let mut in_quote = false;
            while cursor < bytes.len() {
                let b = bytes[cursor];
                if b == b'"' {
                    in_quote = !in_quote;
                } else if b == b'>' && !in_quote {
                    cursor += 1;
                    break;
                }
                cursor += 1;
            }
            *pos = cursor;
            let children = if is_void_element(&tag) {
                Vec::new()
            } else {
                parse_html_children(html, pos, Some(&tag))
            };
            out.push(ParsedDom::Element { tag, children });
            continue;
        }
        let start = *pos;
        while *pos < bytes.len() && bytes[*pos] != b'<' {
            *pos += 1;
        }
        out.push(ParsedDom::Text(html[start..*pos].to_owned()));
    }
    out
}

#[test]
fn wir_v11_roundtrip_and_v1_to_v10_backwards_compatibility() {
    // 1. Legacy program still emits v7 byte-identically and decodes with headless=false, surfaces=[].
    let mut legacy = empty_actor("legacy");
    legacy.view = vec![elem("p", vec![text_node(lit_str("hello"))])];
    let legacy_prog = Program {
        actors: vec![legacy.clone()],
        ..Program::default()
    };
    let v7_bytes = encode_program(&legacy_prog);
    assert_eq!(&v7_bytes[..4], &WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(v7_bytes[4..8].try_into().unwrap()),
        WIR_VERSION
    );
    assert_eq!(decode_program(&v7_bytes).unwrap(), legacy_prog);

    // v3, v4, v5, and v10 binaries decode cleanly with default headless=false and surfaces=[].
    for old_bytes in [
        encode_program_v3(&legacy_prog),
        encode_program_v4(&legacy_prog),
        encode_program_v5(&legacy_prog),
    ] {
        let decoded = decode_program(&old_bytes).expect("decode older WIR");
        assert_eq!(decoded.actors.len(), 1);
        assert!(!decoded.actors[0].headless);
        assert!(decoded.actors[0].surfaces.is_empty());
    }

    let cap_prog = Program {
        actors: vec![legacy.clone()],
        capabilities: vec![("set_x".into(), "shared".into(), "x".into())],
        ..Program::default()
    };
    let v10_bytes = encode_program(&cap_prog);
    assert_eq!(
        u32::from_le_bytes(v10_bytes[4..8].try_into().unwrap()),
        WIR_CAP_TABLE_VERSION
    );
    let decoded_v10 = decode_program(&v10_bytes).expect("decode v10");
    assert_eq!(decoded_v10, cap_prog);
    assert!(!decoded_v10.actors[0].headless);
    assert!(decoded_v10.actors[0].surfaces.is_empty());

    // 2. WIR1 v11 round-trip with mixed legacy, headless, and multi-surface actors + Complete profile.
    let mut worker = empty_actor("sync_worker");
    worker.headless = true;
    worker.state.push(("ticks".into(), Value::Num(0.0)));

    let mut workspace = empty_actor("workspace");
    workspace.surfaces = vec![
        (
            "sidebar".into(),
            vec![elem("nav", vec![text_node(lit_str("Menu"))])],
        ),
        (
            "main_panel-1".into(),
            vec![elem("section", vec![text_node(lit_str("Body"))])],
        ),
    ];

    let v11_prog = Program {
        value_profile: ValueProfile::Complete,
        capabilities: vec![("write_val".into(), "store".into(), "val".into())],
        actors: vec![legacy, worker, workspace],
        ..Program::default()
    };
    let v11_bytes = encode_program(&v11_prog);
    assert_eq!(&v11_bytes[..4], &WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(v11_bytes[4..8].try_into().unwrap()),
        WIR_LAYOUT_VERSION
    );
    assert_eq!(v11_bytes[8], 1, "Complete profile byte must be 1");
    let decoded_v11 = decode_program(&v11_bytes).expect("decode v11");
    assert_eq!(decoded_v11, v11_prog);

    // Reject the first unsupported version before reading the v11 payload.
    let mut future_bytes = v11_bytes.clone();
    future_bytes[4..8].copy_from_slice(&(WIR_FORMATTING_VERSION + 1).to_le_bytes());
    assert_eq!(decode_program(&future_bytes), Err(ERR_BAD_MAGIC));

    // Truncated and trailing bytes on v11 fail closed.
    assert_eq!(
        decode_program(&v11_bytes[..v11_bytes.len() - 1]),
        Err(ERR_TRUNCATED)
    );
    let mut with_trailing = v11_bytes;
    with_trailing.push(0);
    assert_eq!(decode_program(&with_trailing), Err(ERR_TRAILING_BYTES));
}

#[test]
fn wir_v11_rejects_malformed_layout_and_slot_metadata() {
    // 1. Headless actor with non-empty `view`.
    let mut headless_with_view = empty_actor("bad_headless_view");
    headless_with_view.headless = true;
    headless_with_view.view = vec![text_node(lit_str("illegal"))];
    let bytes = encode_program_v11(&Program {
        actors: vec![headless_with_view],
        ..Program::default()
    });
    assert_eq!(decode_program(&bytes), Err(ERR_INVALID_TAG));

    // 2. Headless actor with non-empty `surfaces`.
    let mut headless_with_surfaces = empty_actor("bad_headless_surfaces");
    headless_with_surfaces.headless = true;
    headless_with_surfaces.surfaces = vec![("slot_a".into(), vec![])];
    let bytes = encode_program_v11(&Program {
        actors: vec![headless_with_surfaces],
        ..Program::default()
    });
    assert_eq!(decode_program(&bytes), Err(ERR_INVALID_TAG));

    // 3. Actor with BOTH non-empty `view` AND non-empty `surfaces`.
    let mut mixed = empty_actor("bad_mixed");
    mixed.view = vec![text_node(lit_str("legacy"))];
    mixed.surfaces = vec![("slot_a".into(), vec![text_node(lit_str("named"))])];
    let bytes = encode_program_v11(&Program {
        actors: vec![mixed],
        ..Program::default()
    });
    assert_eq!(decode_program(&bytes), Err(ERR_INVALID_TAG));

    // 4. Invalid slot names: empty, >64 bytes, leading digit, leading hyphen, invalid char.
    let too_long = "a".repeat(65);
    for bad_slot in ["", too_long.as_str(), "1slot", "-slot", "a.b", "a b", "a/b"] {
        let mut a = empty_actor("bad_slot");
        a.surfaces = vec![(bad_slot.to_owned(), vec![])];
        let bytes = encode_program_v11(&Program {
            actors: vec![a],
            ..Program::default()
        });
        assert_eq!(
            decode_program(&bytes),
            Err(ERR_INVALID_TAG),
            "slot name {bad_slot:?} must be rejected"
        );
    }

    // Valid 64-byte slot name with underscores and hyphens is accepted.
    let valid_64 = format!("_{}", "a9-_".repeat(15) + "xyz");
    assert_eq!(valid_64.len(), 64);
    let mut ok_64 = empty_actor("ok_64");
    ok_64.surfaces = vec![(valid_64, vec![])];
    assert!(
        decode_program(&encode_program_v11(&Program {
            actors: vec![ok_64],
            ..Program::default()
        }))
        .is_ok()
    );

    // 5. Duplicate slot name within the same actor.
    let mut dup_same = empty_actor("dup_same");
    dup_same.surfaces = vec![("panel".into(), vec![]), ("panel".into(), vec![])];
    assert_eq!(
        decode_program(&encode_program_v11(&Program {
            actors: vec![dup_same],
            ..Program::default()
        })),
        Err(ERR_INVALID_TAG)
    );

    // 6. Duplicate slot name across two different actors.
    let mut a1 = empty_actor("a1");
    a1.surfaces = vec![("shared_slot".into(), vec![])];
    let mut a2 = empty_actor("a2");
    a2.surfaces = vec![("shared_slot".into(), vec![])];
    assert_eq!(
        decode_program(&encode_program_v11(&Program {
            actors: vec![a1, a2],
            ..Program::default()
        })),
        Err(ERR_INVALID_TAG)
    );

    // 7. Exceeding MAX_ACTOR_SURFACES (65 on a single actor).
    let mut too_many = empty_actor("too_many");
    for i in 0..=MAX_ACTOR_SURFACES {
        too_many.surfaces.push((format!("s_{i}"), vec![]));
    }
    assert_eq!(
        decode_program(&encode_program_v11(&Program {
            actors: vec![too_many],
            ..Program::default()
        })),
        Err(ERR_LIMIT_EXCEEDED)
    );

    // 8. Total surfaces across actors >= FIRST_VDOM_NODE_ID (1024).
    let mut actors_1024 = Vec::new();
    for actor_i in 0..16 {
        let mut a = empty_actor(&format!("a{actor_i}"));
        for surf_i in 0..64 {
            a.surfaces
                .push((format!("slot_{actor_i}_{surf_i}"), vec![]));
        }
        actors_1024.push(a);
    }
    assert_eq!(16 * 64, FIRST_VDOM_NODE_ID as usize);
    assert_eq!(
        decode_program(&encode_program_v11(&Program {
            actors: actors_1024,
            ..Program::default()
        })),
        Err(ERR_LIMIT_EXCEEDED)
    );

    // 9. Non-boolean `headless` byte (2) and mismatched layout slice length fail closed.
    let simple = Program {
        actors: vec![empty_actor("only_one")],
        ..Program::default()
    };
    let valid_v11 = encode_program_v11(&simple);
    // In `valid_v11`, section 10 is the last 9 bytes:
    // [layout_len: u32 = 1][headless: u8 = 0][surfaces_len: u32 = 0].
    let sec10_start = valid_v11.len() - 9;
    assert_eq!(
        u32::from_le_bytes(valid_v11[sec10_start..sec10_start + 4].try_into().unwrap()),
        1
    );
    let mut bad_headless_byte = valid_v11.clone();
    bad_headless_byte[sec10_start + 4] = 2;
    assert_eq!(decode_program(&bad_headless_byte), Err(ERR_INVALID_TAG));

    let mut bad_layout_len = valid_v11[..sec10_start].to_vec();
    bad_layout_len.extend_from_slice(&0u32.to_le_bytes()); // layout_len = 0 != actors.len() (1)
    assert_eq!(decode_program(&bad_layout_len), Err(ERR_INVALID_TAG));
}

#[test]
fn p7_slot_addressed_wfrm_opcodes_roundtrip_and_preserve_legacy_ops() {
    let patches = vec![
        PatchOp::MountRoot {
            root_id: 1,
            actor_idx: 0,
            actor_name: "legacy".into(),
        },
        PatchOp::MountSlotRoot {
            root_id: 2,
            actor_idx: 1,
            slot_id: "sidebar".into(),
            actor_name: "workspace".into(),
        },
        PatchOp::BindRoot {
            root_id: 1,
            actor_idx: 0,
            actor_name: "legacy".into(),
            expected_child_count: 3,
        },
        PatchOp::BindSlotRoot {
            root_id: 2,
            actor_idx: 1,
            slot_id: "sidebar".into(),
            actor_name: "workspace".into(),
            expected_child_count: 5,
        },
    ];
    let bytes = encode_response_frame(&patches, &[], TelemetryStats::default());
    let decoded = decode_response_frame(&bytes).expect("decode P7 frame");
    assert_eq!(decoded.patches, patches);

    // Verify exact opcode bytes on the wire for op 0, op 14, op 16, op 17.
    let single_mount_slot = encode_response_frame(&patches[1..2], &[], TelemetryStats::default());
    assert_eq!(single_mount_slot[8], OP_MOUNT_SLOT_ROOT);
    assert_eq!(OP_MOUNT_SLOT_ROOT, 16);

    let single_bind_slot = encode_response_frame(&patches[3..4], &[], TelemetryStats::default());
    assert_eq!(single_bind_slot[8], OP_BIND_SLOT_ROOT);
    assert_eq!(OP_BIND_SLOT_ROOT, 17);

    let single_mount_legacy = encode_response_frame(&patches[0..1], &[], TelemetryStats::default());
    assert_eq!(single_mount_legacy[8], OP_MOUNT_ROOT);
    assert_eq!(OP_MOUNT_ROOT, 0);

    let single_bind_legacy = encode_response_frame(&patches[2..3], &[], TelemetryStats::default());
    assert_eq!(single_bind_legacy[8], OP_BIND_ROOT);
    assert_eq!(OP_BIND_ROOT, 14);
}

#[test]
fn multi_surface_actor_mount_diff_events_scopes_svg_ids_ssr_and_hydrate() {
    // Actor 0: legacy single-slot actor (root_id = 1, op 0 / op 14).
    let mut legacy = empty_actor("legacy_banner");
    legacy.view = vec![Node::Element {
        tag: "div".into(),
        attributes: vec![("id".into(), "shared_id".into())],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![text_node(lit_str("Banner"))],
    }];

    // Actor 1: multi-surface actor owning "sidebar" and "main" surfaces, with:
    // - shared state `count` rendered in BOTH surfaces
    // - button in "sidebar" incrementing `count`
    // - independent `Node::Scope` with scoped state in BOTH surfaces (testing shared scope survival)
    // - identical local `id="grad"` + SVG `fill="url(#grad)"` in BOTH surfaces (testing collision-free scoping)
    let mut workspace = empty_actor("workspace");
    workspace.state.push(("count".into(), Value::Num(1.0)));
    workspace.scope_fields.push((
        1,
        vec![("note".into(), Value::Text("sidebar-scope-ok".into()))],
    ));
    workspace.scope_fields.push((
        2,
        vec![("note".into(), Value::Text("main-scope-ok".into()))],
    ));
    workspace.actions.push(Action {
        name: "inc".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["count".into()],
            value: Expr::Binary {
                op: BinaryOp::Add,
                lhs: Box::new(state_expr(0, "count")),
                rhs: Box::new(lit_num(1.0)),
            },
        }],
    });
    workspace.actions.push(Action {
        name: "set_main_note".into(),
        scope: Some(2),
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["$scope2".into()],
        body: vec![Stmt::Set {
            scope: Some(2),
            path: vec!["note".into()],
            value: lit_str("updated-main-scope"),
        }],
    });

    let sidebar_nodes = vec![
        Node::Element {
            tag: "button".into(),
            attributes: vec![("id".into(), "shared_id".into())],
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
            children: vec![
                text_node(lit_str("Side:")),
                text_node(state_expr(0, "count")),
            ],
        },
        Node::Scope {
            name: "SideBox".into(),
            instance: 1,
            reference_aliases: vec![],
            children: vec![elem(
                "span",
                vec![text_node(scoped_state_expr(1, 0, "note"))],
            )],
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
                    children: vec![Node::Element {
                        tag: "linearGradient".into(),
                        attributes: vec![("id".into(), "grad".into())],
                        binding: None,
                        events: vec![],
                        dynamic: vec![],
                        children: vec![],
                    }],
                },
                Node::Element {
                    tag: "rect".into(),
                    attributes: vec![("fill".into(), "url(#grad)".into())],
                    binding: None,
                    events: vec![],
                    dynamic: vec![],
                    children: vec![],
                },
            ],
        },
    ];

    let main_nodes = vec![
        Node::Element {
            tag: "p".into(),
            attributes: vec![("id".into(), "shared_id".into())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![
                text_node(lit_str("Main:")),
                text_node(state_expr(0, "count")),
            ],
        },
        Node::Scope {
            name: "MainBox".into(),
            instance: 2,
            reference_aliases: vec![],
            children: vec![Node::Element {
                tag: "button".into(),
                attributes: vec![],
                binding: None,
                events: vec![(
                    "click".into(),
                    EventBinding {
                        action: "set_main_note".into(),
                        arguments: vec![Expr::SrcLocal {
                            name: "$scope2".into(),
                        }],
                        policy: None,
                        activation: None,
                    },
                )],
                dynamic: vec![],
                children: vec![text_node(scoped_state_expr(2, 0, "note"))],
            }],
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
                    children: vec![Node::Element {
                        tag: "linearGradient".into(),
                        attributes: vec![("id".into(), "grad".into())],
                        binding: None,
                        events: vec![],
                        dynamic: vec![],
                        children: vec![],
                    }],
                },
                Node::Element {
                    tag: "rect".into(),
                    attributes: vec![("fill".into(), "url(#grad)".into())],
                    binding: None,
                    events: vec![],
                    dynamic: vec![],
                    children: vec![],
                },
            ],
        },
    ];

    workspace.surfaces = vec![
        ("sidebar".into(), sidebar_nodes),
        ("main".into(), main_nodes),
    ];

    // Actor 2: legacy single-slot actor (root_id = 3, op 0 / op 14) to prove
    // multi-surface root_ids skip reserved legacy roots!
    let mut footer = empty_actor("legacy_footer");
    footer.view = vec![elem("footer", vec![text_node(lit_str("End"))])];

    let program = Program {
        actors: vec![legacy, workspace, footer],
        ..Program::default()
    };

    // --- 1. Client Mount + Live Event & Diff ---
    let mut rt = load_runtime(&program);
    assert_eq!(rt.mount(), 0);
    let mount_frame = decode_response_frame(rt.output()).expect("decode mount frame");

    // Check root mounts:
    // - actor 0 legacy -> MountRoot { root_id: 1 }
    // - actor 1 sidebar -> MountSlotRoot { root_id: 2, slot_id: "sidebar" }
    // - actor 1 main -> MountSlotRoot { root_id: 4, slot_id: "main" } (skips 3 reserved for legacy actor 2!)
    // - actor 2 legacy -> MountRoot { root_id: 3 }
    let mut mount_ops = Vec::new();
    let mut id_attrs = Vec::new();
    let mut fill_attrs = Vec::new();
    let mut listeners = Vec::new();
    for p in &mount_frame.patches {
        match p {
            PatchOp::MountRoot {
                root_id,
                actor_idx,
                actor_name,
            } => mount_ops.push((
                "MountRoot",
                *root_id,
                *actor_idx,
                String::new(),
                actor_name.clone(),
            )),
            PatchOp::MountSlotRoot {
                root_id,
                actor_idx,
                slot_id,
                actor_name,
            } => mount_ops.push((
                "MountSlotRoot",
                *root_id,
                *actor_idx,
                slot_id.clone(),
                actor_name.clone(),
            )),
            PatchOp::SetAttr { name, value, .. } if name == "id" => id_attrs.push(value.clone()),
            PatchOp::SetAttr { name, value, .. } if name == "fill" => {
                fill_attrs.push(value.clone())
            }
            PatchOp::SetEventListener {
                listener_id,
                event_name,
                ..
            } if event_name == "click" => listeners.push(*listener_id),
            _ => {}
        }
    }
    assert_eq!(
        mount_ops,
        vec![
            ("MountRoot", 1, 0, String::new(), "legacy_banner".into()),
            ("MountSlotRoot", 2, 1, "sidebar".into(), "workspace".into()),
            ("MountSlotRoot", 4, 1, "main".into(), "workspace".into()),
            ("MountRoot", 3, 2, String::new(), "legacy_footer".into()),
        ]
    );
    // Legacy actor 0 keeps byte-identical local ID `w-0--shared_id`.
    assert_eq!(id_attrs[0], "w-0--shared_id");
    // Multi-surface actor 1 gets distinct collision-free IDs across sidebar (`s0`) and main (`s1`)!
    assert_eq!(id_attrs[1], "w-1-s0-shared_id");
    assert_eq!(id_attrs[2], "w-1-s0-grad");
    assert_eq!(id_attrs[3], "w-1-s1-shared_id");
    assert_eq!(id_attrs[4], "w-1-s1-grad");
    assert_eq!(fill_attrs, vec!["url(#w-1-s0-grad)", "url(#w-1-s1-grad)"]);

    // Click the button in surface 2 (MainBox scoped action) to mutate scope 2's state.
    assert_eq!(listeners.len(), 2);
    let inc_lid = listeners[0];
    let main_scope_lid = listeners[1];
    let scope_update = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: main_scope_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    assert!(
        scope_update.patches.iter().any(|p| matches!(
            p,
            PatchOp::SetText { text, .. } if text == "updated-main-scope"
        )),
        "scope 2 update should patch text in main surface: {:?}",
        scope_update.patches
    );

    // Click the button in surface 1 (`inc`): MUST update BOTH surfaces AND preserve scope 2's mutated state!
    let inc_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: inc_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let set_texts: Vec<&str> = inc_frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::SetText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        set_texts,
        vec!["2", "2"],
        "both sidebar and main surfaces must update count to 2, and scope 2 must NOT be pruned/reset!"
    );

    // --- 2. SSR + Hydration Parity ---
    let mut ssr_rt = load_runtime(&program);
    assert_eq!(ssr_rt.mount_ssr(), 0);
    let ssr_frame = decode_ssr_frame(ssr_rt.output()).expect("decode ssr frame");
    let slots: Vec<(u32, &str, &str)> = ssr_frame
        .chunks
        .iter()
        .map(|c| (c.actor_idx, c.slot_id.as_str(), c.actor_name.as_str()))
        .collect();
    assert_eq!(
        slots,
        vec![
            (0, "a0", "legacy_banner"),
            (1, "sidebar", "workspace"),
            (1, "main", "workspace"),
            (2, "a2", "legacy_footer"),
        ]
    );
    assert!(ssr_frame.chunks[1].html.contains("Side:<!--wt-->1"));
    assert!(ssr_frame.chunks[1].html.contains("sidebar-scope-ok"));
    assert!(ssr_frame.chunks[2].html.contains("Main:<!--wt-->1"));
    assert!(ssr_frame.chunks[2].html.contains("main-scope-ok"));

    // Hydrate a fresh runtime and verify BindRoot / BindSlotRoot + BindNode match SSR HTML 1:1.
    let mut hyd_rt = load_runtime(&program);
    assert_eq!(hyd_rt.hydrate_prepare(), 0);
    assert_eq!(hyd_rt.hydrate(), 0);
    let hyd_frame = decode_response_frame(hyd_rt.output()).expect("decode hydrate frame");

    let mut dom_tree: BTreeMap<u32, ParsedDom> = BTreeMap::new();
    let mut chunk_by_key: BTreeMap<(u32, String), (&str, Vec<ParsedDom>)> = BTreeMap::new();
    for chunk in &ssr_frame.chunks {
        chunk_by_key.insert(
            (chunk.actor_idx, chunk.slot_id.clone()),
            (chunk.actor_name.as_str(), parse_html_fragment(&chunk.html)),
        );
    }

    let mut bound_roots = Vec::new();
    let mut hyd_inc_lid = None;
    for p in &hyd_frame.patches {
        match p {
            PatchOp::BindRoot {
                root_id,
                actor_idx,
                actor_name,
                expected_child_count,
            } => {
                let slot_key = format!("a{actor_idx}");
                let (exp_name, children) = chunk_by_key
                    .get(&(*actor_idx, slot_key.clone()))
                    .expect("missing legacy SSR chunk");
                assert_eq!(actor_name, exp_name);
                assert_eq!(children.len(), *expected_child_count as usize);
                dom_tree.insert(
                    *root_id,
                    ParsedDom::Element {
                        tag: "div".into(),
                        children: children.clone(),
                    },
                );
                bound_roots.push(("BindRoot", *root_id, *actor_idx, slot_key));
            }
            PatchOp::BindSlotRoot {
                root_id,
                actor_idx,
                slot_id,
                actor_name,
                expected_child_count,
            } => {
                let (exp_name, children) = chunk_by_key
                    .get(&(*actor_idx, slot_id.clone()))
                    .expect("missing named SSR chunk");
                assert_eq!(actor_name, exp_name);
                assert_eq!(children.len(), *expected_child_count as usize);
                dom_tree.insert(
                    *root_id,
                    ParsedDom::Element {
                        tag: "div".into(),
                        children: children.clone(),
                    },
                );
                bound_roots.push(("BindSlotRoot", *root_id, *actor_idx, slot_id.clone()));
            }
            PatchOp::BindNode {
                node_id,
                parent_id,
                child_index,
                kind,
                tag,
                expected_child_count,
            } => {
                let ParsedDom::Element { children, .. } =
                    dom_tree.get_mut(parent_id).expect("missing parent")
                else {
                    panic!("parent not element");
                };
                let child = &mut children[*child_index as usize];
                match *kind {
                    BIND_EMPTY_TEXT => {
                        assert_eq!(child, &ParsedDom::Comment("wte".into()));
                        *child = ParsedDom::Text(String::new());
                    }
                    BIND_TEXT => match child {
                        ParsedDom::Text(actual) => assert_eq!(actual, tag),
                        other => panic!("expected text, got {other:?}"),
                    },
                    BIND_ELEMENT | BIND_SVG => match child {
                        ParsedDom::Element {
                            tag: dom_tag,
                            children: dom_children,
                        } => {
                            assert!(dom_tag.eq_ignore_ascii_case(tag));
                            assert_eq!(dom_children.len(), *expected_child_count as usize);
                        }
                        other => panic!("expected element {tag}, got {other:?}"),
                    },
                    other => panic!("bad bind kind {other}"),
                }
                let bound = child.clone();
                dom_tree.insert(*node_id, bound);
            }
            PatchOp::SetEventListener {
                listener_id,
                event_name,
                ..
            } if event_name == "click" && hyd_inc_lid.is_none() => {
                hyd_inc_lid = Some(*listener_id);
            }
            PatchOp::CreateElement { .. }
            | PatchOp::CreateText { .. }
            | PatchOp::InsertChild { .. }
            | PatchOp::MountRoot { .. }
            | PatchOp::MountSlotRoot { .. } => {
                panic!("hydration must not emit creation/mount op: {p:?}");
            }
            _ => {}
        }
    }
    assert_eq!(
        bound_roots,
        vec![
            ("BindRoot", 1, 0, "a0".into()),
            ("BindSlotRoot", 2, 1, "sidebar".into()),
            ("BindSlotRoot", 4, 1, "main".into()),
            ("BindRoot", 3, 2, "a2".into()),
        ]
    );

    // Post-hydration click updates both surfaces cleanly.
    let post_hyd = dispatch(
        &mut hyd_rt,
        EventInput::DomEvent {
            listener_id: hyd_inc_lid.expect("hydrated click listener"),
            payload: EventPayload::None { mods: 0 },
        },
    );
    let post_texts: Vec<&str> = post_hyd
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::SetText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(post_texts, vec!["2", "2"]);
}

#[test]
fn headless_actor_runs_resources_and_shared_store_writes_with_zero_dom_or_ssr() {
    // Actor 0: headless data-fetcher writing fetched value to shared DataStore via capability.
    let mut headless = empty_actor("poller");
    headless.headless = true;
    headless.uses.push("set_status".into());
    headless.state.push(("local_runs".into(), Value::Num(0.0)));
    headless.resources.push(Resource {
        name: "feed".into(),
        operation: "fetch_status".into(),
        op_kind: OP_QUERY,
        query: None,
        argument: Expr::Literal(Value::Null),
        when: None,
        watch: None,
        ready: Some("on_feed_ready".into()),
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    headless.resource_order.push("feed".into());
    headless.actions.push(Action {
        name: "on_feed_ready".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![
            Stmt::Set {
                scope: None,
                path: vec!["local_runs".into()],
                value: Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(state_expr(0, "local_runs")),
                    rhs: Box::new(lit_num(1.0)),
                },
            },
            Stmt::Invoke {
                capability: "set_status".into(),
                store: "shared".into(),
                field: "status".into(),
                argument: Expr::SrcResource {
                    name: "feed".into(),
                    member: "data".into(),
                },
            },
        ],
    });

    // Actor 1: visible multi-surface peer reading `shared.status`.
    let mut viewer = empty_actor("viewer");
    viewer.reads.push("shared".into());
    viewer.surfaces = vec![
        (
            "badge".into(),
            vec![elem(
                "span",
                vec![text_node(Expr::SrcData {
                    store: "shared".into(),
                    field: "status".into(),
                })],
            )],
        ),
        (
            "detail".into(),
            vec![elem(
                "p",
                vec![text_node(Expr::SrcData {
                    store: "shared".into(),
                    field: "status".into(),
                })],
            )],
        ),
    ];

    let program = Program {
        operations: vec![OperationSpec {
            name: "fetch_status".into(),
            kind: OP_QUERY,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![DataStore {
            name: "shared".into(),
            fields: vec![("status".into(), Value::Text("booting".into()))],
        }],
        capabilities: vec![("set_status".into(), "shared".into(), "status".into())],
        actors: vec![headless, viewer],
        ..Program::default()
    };

    // 1. Mount: headless emits ZERO MountRoot/MountSlotRoot ops, but DOES emit its Fetch effect!
    let mut rt = load_runtime(&program);
    assert_eq!(rt.mount(), 0);
    let mount_frame = decode_response_frame(rt.output()).expect("decode mount");
    assert!(
        !mount_frame.patches.iter().any(|p| matches!(
            p,
            PatchOp::MountRoot { actor_idx: 0, .. }
                | PatchOp::MountSlotRoot { actor_idx: 0, .. }
                | PatchOp::BindRoot { actor_idx: 0, .. }
                | PatchOp::BindSlotRoot { actor_idx: 0, .. }
        )),
        "headless actor 0 must emit zero mount/bind ops: {:?}",
        mount_frame.patches
    );
    let slot_mounts: Vec<(&str, u32)> = mount_frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::MountSlotRoot {
                slot_id,
                actor_idx,
                root_id,
                ..
            } => {
                assert_eq!(*actor_idx, 1);
                Some((slot_id.as_str(), *root_id))
            }
            _ => None,
        })
        .collect();
    assert_eq!(slot_mounts, vec![("badge", 1), ("detail", 2)]);

    let fetch_id = match mount_frame.effects.as_slice() {
        [
            EffectIntent::Fetch {
                effect_id,
                actor_idx,
                operation,
                ..
            },
        ] => {
            assert_eq!(*actor_idx, 0);
            assert_eq!(operation, "fetch_status");
            *effect_id
        }
        other => panic!("expected 1 fetch effect from headless actor, got {other:?}"),
    };

    // 2. Deliver response to headless actor -> runs ready action -> updates shared store -> diffs peer surfaces!
    let deliv = deliver_ok(&mut rt, fetch_id, r#""healthy""#);
    let updated_texts: Vec<&str> = deliv
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::SetText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(updated_texts, vec!["healthy", "healthy"]);

    // 3. SSR: headless actor emits ZERO SsrChunks; delivering response updates only peer chunks!
    let mut ssr_rt = load_runtime(&program);
    assert_eq!(ssr_rt.set_ssr_context(SsrContext::default()), 0);
    assert_eq!(ssr_rt.mount_ssr(), 0);
    let ssr_mount = decode_ssr_frame(ssr_rt.output()).expect("decode ssr mount");
    assert_eq!(ssr_mount.chunks.len(), 2);
    assert!(ssr_mount.chunks.iter().all(|c| c.actor_idx == 1));
    assert_eq!(ssr_mount.chunks[0].slot_id, "badge");
    assert_eq!(ssr_mount.chunks[0].html, "<span>booting</span>");
    assert_eq!(ssr_mount.chunks[1].slot_id, "detail");
    assert_eq!(ssr_mount.chunks[1].html, "<p>booting</p>");

    let ssr_fetch_id = match ssr_mount.effects.as_slice() {
        [EffectIntent::Fetch { effect_id, .. }] => *effect_id,
        other => panic!("expected 1 ssr fetch effect, got {other:?}"),
    };
    let ssr_deliv_bytes = encode_deliver_response(ssr_fetch_id, r#""online""#);
    let len = ssr_rt.set_input_bytes(&ssr_deliv_bytes).unwrap();
    assert_eq!(ssr_rt.deliver_response_from_input(len), 0);
    let ssr_dirty = decode_ssr_frame(ssr_rt.output()).expect("decode ssr dirty");
    assert_eq!(ssr_dirty.chunks.len(), 2);
    assert!(ssr_dirty.chunks.iter().all(|c| c.actor_idx == 1));
    assert_eq!(ssr_dirty.chunks[0].html, "<span>online</span>");
    assert_eq!(ssr_dirty.chunks[1].html, "<p>online</p>");

    // 4. Hydrate: headless actor emits ZERO BindRoot/BindSlotRoot ops.
    let mut hyd_rt = load_runtime(&program);
    assert_eq!(hyd_rt.hydrate_prepare(), 0);
    let hyd_prep = decode_response_frame(hyd_rt.output()).expect("decode hydrate_prepare");
    let hyd_fetch_id = match hyd_prep.effects.as_slice() {
        [EffectIntent::Fetch { effect_id, .. }] => *effect_id,
        other => panic!("expected 1 hydrate fetch effect, got {other:?}"),
    };
    let _ = deliver_ok(&mut hyd_rt, hyd_fetch_id, r#""online""#);
    assert_eq!(hyd_rt.hydrate(), 0);
    let hyd_frame = decode_response_frame(hyd_rt.output()).expect("decode hydrate");
    assert!(
        !hyd_frame.patches.iter().any(|p| matches!(
            p,
            PatchOp::BindRoot { actor_idx: 0, .. } | PatchOp::BindSlotRoot { actor_idx: 0, .. }
        )),
        "headless actor 0 must emit zero bind ops on hydrate"
    );
    let bind_slots: Vec<&str> = hyd_frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::BindSlotRoot {
                actor_idx: 1,
                slot_id,
                ..
            } => Some(slot_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(bind_slots, vec!["badge", "detail"]);
}

#[test]
fn headless_only_program_emits_zero_patches_and_zero_ssr_chunks() {
    let mut only_headless = empty_actor("bg_only");
    only_headless.headless = true;
    let prog = Program {
        actors: vec![only_headless],
        ..Program::default()
    };

    let mut rt = load_runtime(&prog);
    assert_eq!(rt.mount(), 0);
    let mount = decode_response_frame(rt.output()).unwrap();
    assert!(mount.patches.is_empty());
    assert_eq!(mount.telemetry.vdom_nodes_live, 0);

    let mut ssr_rt = load_runtime(&prog);
    assert_eq!(ssr_rt.mount_ssr(), 0);
    let ssr = decode_ssr_frame(ssr_rt.output()).unwrap();
    assert!(ssr.chunks.is_empty());

    let mut hyd_rt = load_runtime(&prog);
    assert_eq!(hyd_rt.hydrate(), 0);
    let hyd = decode_response_frame(hyd_rt.output()).unwrap();
    assert!(hyd.patches.is_empty());
}

#[test]
fn c_abi_exports_work_with_v11_multi_surface_and_headless_program() {
    let required_caps = CAP_NEEDS_WIR | CAP_SSR_HTML | CAP_HYDRATE | CAP_ISOLATED_BIND;
    assert_eq!(actor_capabilities_flags() & required_caps, required_caps);

    let mut bg = empty_actor("bg");
    bg.headless = true;
    let mut ui = empty_actor("ui");
    ui.surfaces = vec![
        (
            "top".into(),
            vec![elem("h1", vec![text_node(lit_str("T"))])],
        ),
        (
            "bottom".into(),
            vec![elem("p", vec![text_node(lit_str("B"))])],
        ),
    ];
    let wir = encode_program(&Program {
        actors: vec![bg, ui],
        ..Program::default()
    });

    let _ = actor_dispose();
    let ptr = actor_input_ptr(wir.len() as u32);
    assert_ne!(ptr, 0);
    // SAFETY: `actor_input_ptr` returns a writable buffer of at least `wir.len()` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(wir.as_ptr(), ptr as *mut u8, wir.len());
    }
    assert_eq!(actor_load_program(wir.len() as u32), 2);
    assert_eq!(actor_mount(), 0);
    let out_len = actor_output_len() as usize;
    let out_ptr = actor_output_ptr() as *const u8;
    // SAFETY: `actor_output_ptr` / `actor_output_len` point to the runtime's output slice.
    let mount_bytes = unsafe { std::slice::from_raw_parts(out_ptr, out_len) };
    let mount_frame = decode_response_frame(mount_bytes).expect("decode C-ABI mount");
    let slots: Vec<&str> = mount_frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::MountSlotRoot { slot_id, .. } => Some(slot_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(slots, vec!["top", "bottom"]);

    // SSR via C-ABI.
    assert_eq!(actor_mount_ssr(), 0);
    let ssr_len = actor_output_len() as usize;
    let ssr_ptr = actor_output_ptr() as *const u8;
    // SAFETY: `actor_output_ptr` / `actor_output_len` point to the runtime's output slice.
    let ssr_bytes = unsafe { std::slice::from_raw_parts(ssr_ptr, ssr_len) };
    let ssr_frame = decode_ssr_frame(ssr_bytes).expect("decode C-ABI ssr");
    assert_eq!(ssr_frame.chunks.len(), 2);
    assert_eq!(ssr_frame.chunks[0].slot_id, "top");
    assert_eq!(ssr_frame.chunks[1].slot_id, "bottom");

    // Hydrate via C-ABI.
    assert_eq!(actor_hydrate_prepare(), 0);
    assert_eq!(actor_hydrate(), 0);
    let hyd_len = actor_output_len() as usize;
    let hyd_ptr = actor_output_ptr() as *const u8;
    // SAFETY: `actor_output_ptr` / `actor_output_len` point to the runtime's output slice.
    let hyd_bytes = unsafe { std::slice::from_raw_parts(hyd_ptr, hyd_len) };
    let hyd_frame = decode_response_frame(hyd_bytes).expect("decode C-ABI hydrate");
    let bind_slots: Vec<&str> = hyd_frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::BindSlotRoot { slot_id, .. } => Some(slot_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(bind_slots, vec!["top", "bottom"]);

    assert_eq!(actor_dispose(), 0);
}

#[test]
fn ssr_strips_reserved_framework_attrs_while_preserving_controlled_cid() {
    let mut actor = empty_actor("spoof");
    actor.view = vec![Node::Element {
        tag: "div".into(),
        attributes: vec![
            ("class".into(), "safe".into()),
            ("data-wodget-slot".into(), "hijack".into()),
            ("DATA-WODGET-CUSTOM".into(), "1".into()),
            ("data-wodget".into(), "1".into()),
            ("data-actor-root".into(), "0".into()),
            ("data-compartment".into(), "other".into()),
            ("data-ifc-actor".into(), "other".into()),
            ("data-user-ok".into(), "yes".into()),
        ],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![Node::Element {
            tag: "input".into(),
            attributes: vec![
                ("type".into(), "text".into()),
                ("data-wodget-cid".into(), "spoofed-cid".into()),
                ("data-wodget-slot".into(), "bad".into()),
            ],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![],
        }],
    }];
    let prog = Program {
        actors: vec![actor],
        ..Program::default()
    };
    let mut rt = load_runtime(&prog);
    assert_eq!(rt.set_ssr_context(SsrContext::default()), 0);
    assert_eq!(rt.mount_ssr(), 0);
    let frame = decode_ssr_frame(rt.output()).expect("decode ssr frame");
    assert_eq!(frame.chunks.len(), 1);
    let html = &frame.chunks[0].html;
    assert!(html.contains(r#"class="safe""#), "html={html}");
    assert!(html.contains(r#"data-user-ok="yes""#), "html={html}");
    assert!(!html.contains("data-wodget-slot"), "html={html}");
    assert!(!html.contains("DATA-WODGET-CUSTOM"), "html={html}");
    assert!(!html.contains("data-wodget=\"1\""), "html={html}");
    assert!(!html.contains("data-actor-root"), "html={html}");
    assert!(!html.contains("data-compartment"), "html={html}");
    assert!(!html.contains("data-ifc-actor"), "html={html}");
    assert!(!html.contains("spoofed-cid"), "html={html}");
    assert!(
        html.contains(r#"data-wodget-cid="a0/n0/n0|t=text""#),
        "controlled data-wodget-cid must still be emitted: html={html}"
    );
}

#[test]
fn wir_v11_rejects_a0_collision_headless_interactions_and_actor_overflow() {
    // 1. Bare-view actor 0 (`a0`) colliding with named surface slot `a0`.
    let mut bare = empty_actor("bare");
    bare.view = vec![elem("p", vec![text_node(lit_str("hi"))])];
    let mut named = empty_actor("named");
    named.surfaces = vec![("a0".into(), vec![elem("p", vec![text_node(lit_str("x"))])])];
    assert_eq!(
        decode_program(&encode_program_v11(&Program {
            actors: vec![bare.clone(), named],
            ..Program::default()
        })),
        Err(ERR_INVALID_TAG)
    );

    // 2. Reverse order: named surface `a1` before bare-view actor 1.
    let mut named_first = empty_actor("named_first");
    named_first.surfaces = vec![("a1".into(), vec![elem("p", vec![text_node(lit_str("x"))])])];
    assert_eq!(
        decode_program(&encode_program_v11(&Program {
            actors: vec![named_first, bare],
            ..Program::default()
        })),
        Err(ERR_INVALID_TAG)
    );

    // 3. Headless actor with non-empty `interactions` rejected.
    let mut bad_headless = empty_actor("bad_headless_inter");
    bad_headless.headless = true;
    bad_headless.interactions.push(Interaction {
        name: "dnd".into(),
        action: "drop".into(),
        accept: Expr::Literal(Value::Bool(true)),
    });
    assert_eq!(
        decode_program(&encode_program_v11(&Program {
            actors: vec![bad_headless],
            ..Program::default()
        })),
        Err(ERR_INVALID_TAG)
    );

    // 4. `actors.len() >= FIRST_VDOM_NODE_ID` (1024 actors) rejected.
    let mut many_actors = Vec::with_capacity(FIRST_VDOM_NODE_ID as usize);
    for i in 0..FIRST_VDOM_NODE_ID {
        let mut a = empty_actor(&format!("h{i}"));
        a.headless = true;
        many_actors.push(a);
    }
    assert_eq!(
        decode_program(&encode_program_v11(&Program {
            actors: many_actors,
            ..Program::default()
        })),
        Err(ERR_LIMIT_EXCEEDED)
    );
}
