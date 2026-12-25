use actor_wasm_runtime::{
    actor_abi_version, actor_deliver_invalidation, actor_deliver_store_update,
    actor_deliver_store_update_batch, actor_dispose, actor_input_ptr, actor_load_program,
    actor_load_program_for_actor, actor_mount, actor_output_len, actor_output_ptr,
    actor_set_isolated_actor,
    ir_bin::{
        ABI_VERSION, Action, Actor, CONC_DROP, DataStore, EFFECT_RELAY_INVALIDATE,
        EFFECT_RELAY_STORE, ERR_INVALID_TAG, ERR_JSON_PARSE, ERR_LIMIT_EXCEEDED,
        ERR_TRAILING_BYTES, ERR_TRUNCATED, ERR_UNINITIALIZED, EffectIntent, EventBinding,
        EventInput, EventPayload, Expr, Function, InvalidationInput, LIFE_ACTOR, MAX_STR_BYTES,
        MAX_VEC_LEN, Node, OP_MUTATION, OP_QUERY, OperationSpec, PatchOp, Program, Resource,
        SsrChunk, SsrContext, Stmt, StoreUpdateInput, StyleParam, TelemetryStats, TypeSpec,
        ZoneTable, ZoneTransition, decode_deliver_invalidation, decode_deliver_store_update,
        decode_deliver_store_update_batch, decode_deliver_store_update_batch_with_profile,
        decode_program, decode_response_frame, decode_response_frame_with_profile,
        decode_ssr_frame_with_profile,
        encode::{
            encode_deliver_invalidation, encode_deliver_response, encode_deliver_store_update,
            encode_deliver_store_update_batch, encode_event_input, encode_program,
            encode_response_frame, encode_ssr_frame,
        },
        slice_program_for_actor,
    },
    runtime::Runtime,
    value::{ScalarSpec, Value, ValueProfile},
};

fn lit_str(s: &str) -> Expr {
    Expr::Literal(Value::Text(s.to_owned()))
}

fn lit_num(n: f64) -> Expr {
    Expr::Literal(Value::Num(n))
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

fn simple_resource(name: &str, operation: &str, argument: Expr) -> Resource {
    Resource {
        name: name.to_owned(),
        operation: operation.to_owned(),
        op_kind: OP_QUERY,
        query: None,
        argument,
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    }
}

fn button_node(label: &str, action: &str) -> Node {
    Node::Element {
        tag: "button".to_owned(),
        attributes: vec![("id".to_owned(), "btn".to_owned())],
        binding: None,
        events: vec![(
            "click".to_owned(),
            EventBinding {
                action: action.to_owned(),
                arguments: vec![],
                policy: None,
                activation: None,
            },
        )],
        dynamic: vec![],
        children: vec![Node::Text {
            value: lit_str(label),
        }],
    }
}

fn build_multi_actor_program() -> Program {
    let mut writer = empty_actor("writer");
    writer.reads = vec!["board".to_owned()];
    writer.uses = vec![
        "post_msg".to_owned(),
        "bump_count".to_owned(),
        "save_item".to_owned(),
        "host_canvas".to_owned(),
    ];
    writer.actions = vec![
        Action {
            name: "post".to_owned(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::Invoke {
                capability: "post_msg".to_owned(),
                store: "board".to_owned(),
                field: "message".to_owned(),
                argument: lit_str("updated from writer"),
            }],
        },
        Action {
            name: "bump".to_owned(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::InvokeUpdate {
                capability: "bump_count".to_owned(),
                store: "writer_local".to_owned(),
                field: "hits".to_owned(),
                binding: "cur".to_owned(),
                current: lit_num(1.0),
                value: lit_num(2.0),
            }],
        },
        Action {
            name: "save".to_owned(),
            scope: None,
            concurrency: CONC_DROP,
            lifetime: LIFE_ACTOR,
            params: vec![],
            body: vec![Stmt::Await {
                settled: false,
                effect: OP_MUTATION,
                name: Some("res".to_owned()),
                operation: "save_item".to_owned(),
                argument: Expr::Record(vec![("id".to_owned(), lit_str("42"))]),
            }],
        },
    ];
    writer.view = vec![
        Node::Element {
            tag: "p".to_owned(),
            attributes: vec![("id".to_owned(), "msg".to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: Expr::SrcData {
                    store: "board".to_owned(),
                    field: "message".to_owned(),
                },
            }],
        },
        button_node("Post", "post"),
        button_node("Bump", "bump"),
        button_node("Save", "save"),
        Node::Host {
            operation: "host_canvas".to_owned(),
            argument: Expr::Record(vec![]),
            event: Box::new(EventBinding {
                action: "post".to_owned(),
                arguments: vec![],
                policy: None,
                activation: None,
            }),
            reference: None,
            attributes: vec![],
        },
    ];

    let mut reader = empty_actor("reader");
    reader.reads = vec!["board".to_owned()];
    reader.uses = vec!["list_items".to_owned(), "get_profile".to_owned()];
    reader.resources = vec![
        simple_resource(
            "items",
            "list_items",
            Expr::Record(vec![(
                "filter".to_owned(),
                Expr::SrcData {
                    store: "board".to_owned(),
                    field: "message".to_owned(),
                },
            )]),
        ),
        simple_resource("profile", "get_profile", Expr::Record(vec![])),
    ];
    reader.resource_order = vec!["items".to_owned(), "profile".to_owned()];
    reader.view = vec![Node::Element {
        tag: "section".to_owned(),
        attributes: vec![("id".to_owned(), "panel".to_owned())],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![Node::Text {
            value: Expr::SrcData {
                store: "board".to_owned(),
                field: "message".to_owned(),
            },
        }],
    }];

    let mut peer = empty_actor("peer_secret_actor");
    peer.reads = vec!["secret_store".to_owned()];
    peer.uses = vec!["peer_only_op".to_owned()];
    peer.state = vec![(
        "secret_key".to_owned(),
        Value::Text("top-secret".to_owned()),
    )];
    peer.resources = vec![simple_resource("r", "peer_only_op", Expr::Record(vec![]))];
    peer.resource_order = vec!["r".to_owned()];
    peer.view = vec![Node::Element {
        tag: "div".to_owned(),
        attributes: vec![("id".to_owned(), "secret-box".to_owned())],
        binding: None,
        events: vec![],
        dynamic: vec![],
        children: vec![Node::Text {
            value: lit_str("peer-only-content"),
        }],
    }];

    Program {
        value_profile: ValueProfile::Bounded,
        scalars: vec![("Tag".to_owned(), ScalarSpec::Uuid)],
        operations: vec![
            OperationSpec {
                name: "save_item".to_owned(),
                kind: OP_MUTATION,
                invalidates: vec![
                    (vec!["list_items".to_owned()], None),
                    (vec!["other_query".to_owned()], None),
                    (vec!["detail_item".to_owned()], Some("Applied".to_owned())),
                    (vec!["never_hit".to_owned()], Some("OtherTag".to_owned())),
                ],
                output_type: None,
                item_type: None,
            },
            OperationSpec {
                name: "list_items".to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            },
            OperationSpec {
                name: "get_profile".to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            },
            OperationSpec {
                name: "host_canvas".to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            },
            OperationSpec {
                name: "peer_only_op".to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            },
        ],
        data_stores: vec![
            DataStore {
                name: "board".to_owned(),
                fields: vec![
                    ("message".to_owned(), Value::Text("initial".to_owned())),
                    ("count".to_owned(), Value::Num(0.0)),
                    ("note".to_owned(), Value::Null),
                ],
            },
            DataStore {
                name: "writer_local".to_owned(),
                fields: vec![("hits".to_owned(), Value::Num(0.0))],
            },
            DataStore {
                name: "secret_store".to_owned(),
                fields: vec![("token".to_owned(), Value::Text("hidden".to_owned()))],
            },
        ],
        functions: vec![Function {
            name: "id_fn".to_owned(),
            params: vec!["x".to_owned()],
            body: Expr::SrcLocal {
                name: "x".to_owned(),
            },
        }],
        actors: vec![writer, reader, peer],
        style_params: vec![StyleParam {
            name: "--gap".to_owned(),
            unit: "px".to_owned(),
            min: 0.0,
            max: 64.0,
        }],
        type_table: vec![TypeSpec::Text],
        zone_tables: vec![ZoneTable {
            name: "UTC".to_owned(),
            start_utc: 0,
            end_utc: 1000,
            initial_offset: 0,
            transitions: vec![ZoneTransition { at: 500, offset: 0 }],
        }],
        capabilities: vec![
            (
                "post_msg".to_owned(),
                "board".to_owned(),
                "message".to_owned(),
            ),
            (
                "bump_count".to_owned(),
                "writer_local".to_owned(),
                "hits".to_owned(),
            ),
        ],
        store_field_types: vec![
            vec![
                TypeSpec::Text,
                TypeSpec::Number,
                TypeSpec::Option(Box::new(TypeSpec::Text)),
            ],
            vec![TypeSpec::Number],
            vec![TypeSpec::Text],
        ],
    }
}

#[test]
fn slice_program_for_actor_strips_peer_actors_stores_and_operations() {
    let program = build_multi_actor_program();
    assert!(slice_program_for_actor(&program, 3).is_none());

    let writer_slice = slice_program_for_actor(&program, 0).expect("writer slice");
    assert_eq!(writer_slice.actors.len(), 1);
    assert_eq!(writer_slice.actors[0].name, "writer");
    let writer_stores: Vec<&str> = writer_slice
        .data_stores
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(writer_stores, vec!["board", "writer_local"]);
    let writer_ops: Vec<&str> = writer_slice
        .operations
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    assert_eq!(writer_ops, vec!["save_item", "host_canvas"]);
    assert_eq!(writer_slice.value_profile, program.value_profile);
    assert_eq!(writer_slice.style_params, program.style_params);
    assert_eq!(writer_slice.type_table, program.type_table);
    assert_eq!(writer_slice.zone_tables, program.zone_tables);
    assert_eq!(writer_slice.capabilities, program.capabilities);
    assert_eq!(
        writer_slice.store_field_types.len(),
        writer_slice.data_stores.len()
    );
    // Peer query names inside `save_item.invalidates` are stripped in the isolated slice.
    let save_op = writer_slice
        .operations
        .iter()
        .find(|o| o.name == "save_item")
        .expect("save_item op");
    assert!(
        save_op
            .invalidates
            .iter()
            .all(|(qs, _)| qs.iter().all(|q| q.is_empty())),
        "remote peer query names must not leak in writer slice invalidates: {:?}",
        save_op.invalidates
    );

    let reader_slice = slice_program_for_actor(&program, 1).expect("reader slice");
    assert_eq!(reader_slice.actors.len(), 1);
    assert_eq!(reader_slice.actors[0].name, "reader");
    assert!(
        reader_slice.capabilities.is_empty(),
        "peer capabilities must not leak into reader slice"
    );
    let reader_stores: Vec<&str> = reader_slice
        .data_stores
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(reader_stores, vec!["board"]);
    let reader_ops: Vec<&str> = reader_slice
        .operations
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    assert_eq!(reader_ops, vec!["list_items", "get_profile"]);

    // Verify encoded slice binary never leaks peer actor names or secrets.
    let encoded_reader = encode_program(&reader_slice);
    assert!(
        !encoded_reader
            .windows(b"peer_secret_actor".len())
            .any(|w| w == b"peer_secret_actor")
    );
    assert!(
        !encoded_reader
            .windows(b"top-secret".len())
            .any(|w| w == b"top-secret")
    );
    assert!(
        !encoded_reader
            .windows(b"secret_store".len())
            .any(|w| w == b"secret_store")
    );
    let roundtrip = decode_program(&encoded_reader).expect("decode sliced program");
    assert_eq!(roundtrip, reader_slice);
}

#[test]
fn relay_wire_codecs_roundtrip_and_reject_malformed_bytes() {
    let effects = vec![
        EffectIntent::RelayStoreWrite {
            actor_idx: 2,
            capability: "post_msg".to_owned(),
            store: "board".to_owned(),
            field: "message".to_owned(),
            value_json: "\"hello\"".to_owned(),
        },
        EffectIntent::RelayInvalidate {
            actor_idx: 0,
            operation: "save_item".to_owned(),
            when_tag: None,
        },
        EffectIntent::RelayInvalidate {
            actor_idx: 0,
            operation: "save_item".to_owned(),
            when_tag: Some("Applied".to_owned()),
        },
    ];
    let telemetry = TelemetryStats {
        effects_emitted: 3,
        ..TelemetryStats::default()
    };

    // WFRM roundtrip
    let wfrm = encode_response_frame(&[], &effects, telemetry);
    assert!(wfrm.contains(&EFFECT_RELAY_STORE));
    assert!(wfrm.contains(&EFFECT_RELAY_INVALIDATE));
    let decoded_wfrm = decode_response_frame(&wfrm).expect("decode WFRM");
    assert_eq!(decoded_wfrm.effects, effects);

    // WSRM roundtrip
    let chunks = vec![SsrChunk {
        actor_idx: 2,
        slot_id: "a2".to_owned(),
        actor_name: "peer".to_owned(),
        html: "<p>ok</p>".to_owned(),
    }];
    let wsrm = encode_ssr_frame(&chunks, &effects, telemetry);
    let decoded_wsrm =
        decode_ssr_frame_with_profile(&wsrm, ValueProfile::Bounded).expect("decode WSRM");
    assert_eq!(decoded_wsrm.chunks, chunks);
    assert_eq!(decoded_wsrm.effects, effects);

    // StoreUpdateInput codec
    let store_in = StoreUpdateInput {
        store: "board".to_owned(),
        field: "message".to_owned(),
        relay_seq: 9,
        value_json: "\"ok\"".to_owned(),
    };
    let mut store_bytes = encode_deliver_store_update(&store_in);
    assert_eq!(decode_deliver_store_update(&store_bytes), Ok(store_in));
    store_bytes.push(0xAA);
    assert_eq!(
        decode_deliver_store_update(&store_bytes),
        Err(ERR_TRAILING_BYTES)
    );
    store_bytes.truncate(3);
    assert_eq!(
        decode_deliver_store_update(&store_bytes),
        Err(ERR_TRUNCATED)
    );

    // InvalidationInput codec
    let inv_in = InvalidationInput {
        operation: "list_items".to_owned(),
        relay_seq: 11,
        is_late: true,
    };
    let mut inv_bytes = encode_deliver_invalidation(&inv_in);
    assert_eq!(decode_deliver_invalidation(&inv_bytes), Ok(inv_in));
    // Corrupt bool tag (last byte) to invalid tag 2
    *inv_bytes.last_mut().unwrap() = 2;
    assert_eq!(
        decode_deliver_invalidation(&inv_bytes),
        Err(ERR_INVALID_TAG)
    );
    inv_bytes.pop();
    assert_eq!(decode_deliver_invalidation(&inv_bytes), Err(ERR_TRUNCATED));
}

#[test]
fn isolated_actor_stamps_global_idx_on_dom_ssr_hydrate_and_effects() {
    let program = build_multi_actor_program();
    let full_wir = encode_program(&program);

    // Fail-closed checks for set_isolated_actor
    let mut rt_err = Runtime::new();
    assert_eq!(rt_err.set_isolated_actor(0), ERR_UNINITIALIZED);
    let len = rt_err.set_input_bytes(&full_wir).unwrap();
    assert_eq!(rt_err.load_program_from_input(len), 3);
    assert_eq!(
        rt_err.set_isolated_actor(1),
        ERR_INVALID_TAG,
        "must reject multi-actor program in set_isolated_actor"
    );
    assert_eq!(
        rt_err.load_program_for_actor_from_input(len, 99),
        ERR_INVALID_TAG
    );

    // Path A: load_program_for_actor_from_input(full_wir, 1)
    let mut rt_dom = Runtime::new();
    let len = rt_dom.set_input_bytes(&full_wir).unwrap();
    assert_eq!(rt_dom.load_program_for_actor_from_input(len, 1), 1);
    assert_eq!(rt_dom.mount(), 0);
    let mount_frame = decode_response_frame(rt_dom.output()).unwrap();
    // Cannot change isolated actor after mount
    assert_eq!(rt_dom.set_isolated_actor(2), ERR_INVALID_TAG);
    assert!(mount_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::MountRoot { actor_idx: 1, actor_name, .. } if actor_name == "reader"
    )));
    // Scoped DOM ID stamped with global actor_idx 1 (`w-1--panel`), matching legacy Actor 1
    assert!(mount_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetAttr { name, value, .. } if name == "id" && value == "w-1--panel"
    )));
    assert!(mount_frame.effects.iter().any(|e| matches!(
        e,
        EffectIntent::Fetch { actor_idx: 1, operation, .. } if operation == "list_items"
    )));

    // Path B: pre-sliced WIR + set_isolated_actor(1) in SSR + hydrate
    let sliced = slice_program_for_actor(&program, 1).unwrap();
    let sliced_wir = encode_program(&sliced);
    let mut rt_ssr = Runtime::new();
    let slen = rt_ssr.set_input_bytes(&sliced_wir).unwrap();
    assert_eq!(rt_ssr.load_program_from_input(slen), 1);
    assert_eq!(rt_ssr.set_isolated_actor(1), 0);
    assert_eq!(rt_ssr.mount_ssr(), 0);
    let ssr_frame = decode_ssr_frame_with_profile(rt_ssr.output(), ValueProfile::Bounded).unwrap();
    assert_eq!(ssr_frame.chunks.len(), 1);
    assert_eq!(ssr_frame.chunks[0].actor_idx, 1);
    assert_eq!(ssr_frame.chunks[0].slot_id, "a1");
    assert_eq!(ssr_frame.chunks[0].actor_name, "reader");
    assert!(ssr_frame.chunks[0].html.contains("id=\"w-1--panel\""));
    assert!(ssr_frame.effects.iter().any(|e| matches!(
        e,
        EffectIntent::Fetch { actor_idx: 1, operation, .. } if operation == "list_items"
    )));

    // Hydrate stamps BindRoot with global actor_idx 1
    let mut rt_hyd = Runtime::new();
    let slen = rt_hyd.set_input_bytes(&sliced_wir).unwrap();
    assert_eq!(rt_hyd.load_program_from_input(slen), 1);
    assert_eq!(rt_hyd.set_isolated_actor(1), 0);
    assert_eq!(rt_hyd.hydrate_prepare(), 0);
    assert_eq!(rt_hyd.hydrate(), 0);
    let hyd_frame = decode_response_frame(rt_hyd.output()).unwrap();
    assert!(hyd_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::BindRoot { actor_idx: 1, actor_name, .. } if actor_name == "reader"
    )));

    // Named surfaces stamp MountSlotRoot / BindSlotRoot / SsrChunk with global actor_idx
    let mut surf_actor = empty_actor("panel_actor");
    surf_actor.surfaces = vec![(
        "sidebar".to_owned(),
        vec![Node::Text {
            value: lit_str("hi"),
        }],
    )];
    let surf_prog = Program {
        actors: vec![empty_actor("first"), surf_actor],
        ..Program::default()
    };
    let surf_wir = encode_program(&surf_prog);
    let mut rt_surf = Runtime::new();
    let slen = rt_surf.set_input_bytes(&surf_wir).unwrap();
    assert_eq!(rt_surf.load_program_for_actor_from_input(slen, 1), 1);
    assert_eq!(rt_surf.mount(), 0);
    let sf = decode_response_frame(rt_surf.output()).unwrap();
    assert!(sf.patches.iter().any(|p| matches!(
        p,
        PatchOp::MountSlotRoot { actor_idx: 1, slot_id, .. } if slot_id == "sidebar"
    )));

    let mut rt_surf_hyd = Runtime::new();
    let slen = rt_surf_hyd.set_input_bytes(&surf_wir).unwrap();
    assert_eq!(rt_surf_hyd.load_program_for_actor_from_input(slen, 1), 1);
    assert_eq!(rt_surf_hyd.hydrate(), 0);
    let shf = decode_response_frame(rt_surf_hyd.output()).unwrap();
    assert!(shf.patches.iter().any(|p| matches!(
        p,
        PatchOp::BindSlotRoot { actor_idx: 1, slot_id, .. } if slot_id == "sidebar"
    )));
}

#[test]
fn isolated_write_data_store_and_trigger_op_invalidations_emit_relays() {
    let program = build_multi_actor_program();
    let full_wir = encode_program(&program);

    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&full_wir).unwrap();
    assert_eq!(rt.load_program_for_actor_from_input(len, 0), 1);
    assert_eq!(rt.mount(), 0);
    let mount_frame = decode_response_frame(rt.output()).unwrap();

    // Collect button click listener IDs (Post = 1st, Bump = 2nd, Save = 3rd).
    let click_listeners: Vec<u32> = mount_frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::SetEventListener {
                event_name,
                listener_id,
                ..
            } if event_name == "click" => Some(*listener_id),
            _ => None,
        })
        .collect();
    assert_eq!(click_listeners.len(), 3);

    // 1. Click "Post" -> Stmt::Invoke writes board.message -> updates local view + emits RelayStoreWrite
    let ev = encode_event_input(&EventInput::DomEvent {
        listener_id: click_listeners[0],
        payload: EventPayload::None { mods: 0 },
    });
    let elen = rt.set_input_bytes(&ev).unwrap();
    assert_eq!(rt.dispatch_event_from_input(elen), 0);
    let post_frame = decode_response_frame(rt.output()).unwrap();
    assert!(post_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "updated from writer"
    )));
    assert_eq!(
        post_frame.effects,
        vec![EffectIntent::RelayStoreWrite {
            actor_idx: 0,
            capability: "post_msg".to_owned(),
            store: "board".to_owned(),
            field: "message".to_owned(),
            value_json: "\"updated from writer\"".to_owned(),
        }]
    );

    // 2. Click "Bump" -> Stmt::InvokeUpdate writes writer_local.hits -> emits RelayStoreWrite
    let ev_bump = encode_event_input(&EventInput::DomEvent {
        listener_id: click_listeners[1],
        payload: EventPayload::None { mods: 0 },
    });
    let elen = rt.set_input_bytes(&ev_bump).unwrap();
    assert_eq!(rt.dispatch_event_from_input(elen), 0);
    let bump_frame = decode_response_frame(rt.output()).unwrap();
    assert_eq!(
        bump_frame.effects,
        vec![EffectIntent::RelayStoreWrite {
            actor_idx: 0,
            capability: "bump_count".to_owned(),
            store: "writer_local".to_owned(),
            field: "hits".to_owned(),
            value_json: "2".to_owned(),
        }]
    );

    // 3. Click "Save" -> Stmt::Await save_item -> deliver Applied response -> emits deduplicated RelayInvalidate
    let ev_save = encode_event_input(&EventInput::DomEvent {
        listener_id: click_listeners[2],
        payload: EventPayload::None { mods: 0 },
    });
    let elen = rt.set_input_bytes(&ev_save).unwrap();
    assert_eq!(rt.dispatch_event_from_input(elen), 0);
    let save_frame = decode_response_frame(rt.output()).unwrap();
    let fetch_id = save_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                actor_idx: 0,
                operation,
                ..
            } if operation == "save_item" => Some(*effect_id),
            _ => None,
        })
        .expect("save_item fetch emitted");

    let resp = encode_deliver_response(fetch_id, r#"{"tag":"Applied","value":{"id":"42"}}"#);
    let rlen = rt.set_input_bytes(&resp).unwrap();
    assert_eq!(rt.deliver_response_from_input(rlen), 0);
    let done_frame = decode_response_frame(rt.output()).unwrap();
    assert_eq!(
        done_frame.effects,
        vec![
            EffectIntent::RelayInvalidate {
                actor_idx: 0,
                operation: "save_item".to_owned(),
                when_tag: None,
            },
            EffectIntent::RelayInvalidate {
                actor_idx: 0,
                operation: "save_item".to_owned(),
                when_tag: Some("Applied".to_owned()),
            },
        ]
    );
}

#[test]
fn deliver_store_update_validates_updates_without_echo_and_rolls_back() {
    let program = build_multi_actor_program();
    let full_wir = encode_program(&program);

    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&full_wir).unwrap();
    assert_eq!(rt.load_program_for_actor_from_input(len, 1), 1);
    assert_eq!(rt.mount(), 0);
    let _mount = decode_response_frame(rt.output()).unwrap();

    // Valid store update updates view + flushes dependent resource (`list_items`) with NO RelayStoreWrite echo.
    let ok_bytes = encode_deliver_store_update(&StoreUpdateInput {
        store: "board".to_owned(),
        field: "message".to_owned(),
        relay_seq: 1,
        value_json: "\"broker-relayed\"".to_owned(),
    });
    let ulen = rt.set_input_bytes(&ok_bytes).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(ulen), 0);
    let frame = decode_response_frame(rt.output()).unwrap();
    assert!(frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "broker-relayed"
    )));
    assert!(frame.effects.iter().any(|e| matches!(
        e,
        EffectIntent::Fetch {
            actor_idx: 1,
            operation,
            body_json,
            ..
        } if operation == "list_items" && body_json.contains("broker-relayed")
    )));
    assert!(
        !frame
            .effects
            .iter()
            .any(|e| matches!(e, EffectIntent::RelayStoreWrite { .. })),
        "inbound store update must never echo RelayStoreWrite"
    );

    // Optional field initialized to Null accepts Text -> Null -> Text transitions.
    for (seq, json) in [(2, "\"draft\""), (3, "null"), (4, "\"draft2\"")] {
        let bytes = encode_deliver_store_update(&StoreUpdateInput {
            store: "board".to_owned(),
            field: "note".to_owned(),
            relay_seq: seq,
            value_json: json.to_owned(),
        });
        let blen = rt.set_input_bytes(&bytes).unwrap();
        assert_eq!(rt.deliver_store_update_from_input(blen), 0);
    }

    // Reject unreadable store (not in actor.reads)
    let unread = encode_deliver_store_update(&StoreUpdateInput {
        store: "secret_store".to_owned(),
        field: "token".to_owned(),
        relay_seq: 5,
        value_json: "\"pwn\"".to_owned(),
    });
    let blen = rt.set_input_bytes(&unread).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(blen), ERR_INVALID_TAG);

    // Reject unknown field
    let bad_field = encode_deliver_store_update(&StoreUpdateInput {
        store: "board".to_owned(),
        field: "nonexistent".to_owned(),
        relay_seq: 6,
        value_json: "\"x\"".to_owned(),
    });
    let blen = rt.set_input_bytes(&bad_field).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(blen), ERR_INVALID_TAG);

    // Reject malformed JSON and verify rollback (still renders cleanly on next valid update)
    let bad_json = encode_deliver_store_update(&StoreUpdateInput {
        store: "board".to_owned(),
        field: "message".to_owned(),
        relay_seq: 7,
        value_json: "{not-json".to_owned(),
    });
    let blen = rt.set_input_bytes(&bad_json).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(blen), ERR_JSON_PARSE);

    // Reject type mismatches (number for Text field, null for non-null Text field, string for Num field)
    for (field, wrong_json) in [
        ("message", "123"),
        ("message", "null"),
        ("count", "\"not-a-number\""),
    ] {
        let mismatch = encode_deliver_store_update(&StoreUpdateInput {
            store: "board".to_owned(),
            field: field.to_owned(),
            relay_seq: 8,
            value_json: wrong_json.to_owned(),
        });
        let blen = rt.set_input_bytes(&mismatch).unwrap();
        assert_eq!(
            rt.deliver_store_update_from_input(blen),
            ERR_JSON_PARSE,
            "expected ERR_JSON_PARSE for field={field} json={wrong_json}"
        );
    }

    // Verify previous value "broker-relayed" remained intact after failed updates:
    // sending "broker-relayed" again produces no SetText diff!
    let same_bytes = encode_deliver_store_update(&StoreUpdateInput {
        store: "board".to_owned(),
        field: "message".to_owned(),
        relay_seq: 9,
        value_json: "\"broker-relayed\"".to_owned(),
    });
    let blen = rt.set_input_bytes(&same_bytes).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(blen), 0);
    let noop_frame = decode_response_frame(rt.output()).unwrap();
    assert!(
        !noop_frame
            .patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { .. })),
        "failed deliveries must roll back state cleanly"
    );
}

#[test]
fn deliver_invalidation_refetches_only_matching_resources_without_echo() {
    let program = build_multi_actor_program();
    let full_wir = encode_program(&program);

    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&full_wir).unwrap();
    assert_eq!(rt.load_program_for_actor_from_input(len, 1), 1);
    assert_eq!(rt.mount(), 0);
    let mount_frame = decode_response_frame(rt.output()).unwrap();
    assert_eq!(mount_frame.effects.len(), 2);

    // Deliver initial responses for both resources
    for eff in &mount_frame.effects {
        if let EffectIntent::Fetch { effect_id, .. } = eff {
            let resp = encode_deliver_response(*effect_id, "[]");
            let rlen = rt.set_input_bytes(&resp).unwrap();
            assert_eq!(rt.deliver_response_from_input(rlen), 0);
        }
    }

    // Deliver invalidation for `list_items` -> refetches `list_items` ONLY, no echo!
    let inv = encode_deliver_invalidation(&InvalidationInput {
        operation: "list_items".to_owned(),
        relay_seq: 4,
        is_late: false,
    });
    let ilen = rt.set_input_bytes(&inv).unwrap();
    assert_eq!(rt.deliver_invalidation_from_input(ilen), 0);
    let inv_frame = decode_response_frame(rt.output()).unwrap();
    let fetch_ops: Vec<&str> = inv_frame
        .effects
        .iter()
        .filter_map(|e| match e {
            EffectIntent::Fetch {
                actor_idx: 1,
                operation,
                ..
            } => Some(operation.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(fetch_ops, vec!["list_items"]);
    assert!(
        !inv_frame
            .effects
            .iter()
            .any(|e| matches!(e, EffectIntent::RelayInvalidate { .. })),
        "inbound invalidation must never echo RelayInvalidate"
    );

    // Late invalidation also succeeds cleanly
    let late_inv = encode_deliver_invalidation(&InvalidationInput {
        operation: "list_items".to_owned(),
        relay_seq: 5,
        is_late: true,
    });
    let ilen = rt.set_input_bytes(&late_inv).unwrap();
    assert_eq!(rt.deliver_invalidation_from_input(ilen), 0);
    let late_frame = decode_response_frame(rt.output()).unwrap();
    assert!(late_frame.effects.iter().any(|e| matches!(
        e,
        EffectIntent::Fetch { actor_idx: 1, operation, .. } if operation == "list_items"
    )));

    // Unmatched operation is a clean no-op
    let other_inv = encode_deliver_invalidation(&InvalidationInput {
        operation: "unrelated_query".to_owned(),
        relay_seq: 6,
        is_late: false,
    });
    let ilen = rt.set_input_bytes(&other_inv).unwrap();
    assert_eq!(rt.deliver_invalidation_from_input(ilen), 0);
    let other_frame = decode_response_frame(rt.output()).unwrap();
    assert!(other_frame.effects.is_empty());
    assert!(other_frame.patches.is_empty());
}

#[test]
fn headless_isolated_actor_skips_dom_roots_cleanly() {
    let mut headless = empty_actor("sync_worker");
    headless.headless = true;
    headless.reads = vec!["board".to_owned()];
    headless.uses = vec!["sync_query".to_owned()];
    headless.resources = vec![simple_resource(
        "sync",
        "sync_query",
        Expr::Record(vec![(
            "m".to_owned(),
            Expr::SrcData {
                store: "board".to_owned(),
                field: "message".to_owned(),
            },
        )]),
    )];
    headless.resource_order = vec!["sync".to_owned()];

    let program = Program {
        operations: vec![OperationSpec {
            name: "sync_query".to_owned(),
            kind: OP_QUERY,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![DataStore {
            name: "board".to_owned(),
            fields: vec![("message".to_owned(), Value::Text("a".to_owned()))],
        }],
        actors: vec![empty_actor("ui"), headless],
        ..Program::default()
    };
    let wir = encode_program(&program);

    // DOM mount
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&wir).unwrap();
    assert_eq!(rt.load_program_for_actor_from_input(len, 1), 1);
    assert_eq!(rt.mount(), 0);
    let mf = decode_response_frame(rt.output()).unwrap();
    assert!(mf.patches.is_empty());
    assert_eq!(mf.effects.len(), 1);
    assert!(matches!(
        &mf.effects[0],
        EffectIntent::Fetch { actor_idx: 1, operation, .. } if operation == "sync_query"
    ));

    // Store update triggers resource flush without emitting DOM patches
    let upd = encode_deliver_store_update(&StoreUpdateInput {
        store: "board".to_owned(),
        field: "message".to_owned(),
        relay_seq: 1,
        value_json: "\"b\"".to_owned(),
    });
    let ulen = rt.set_input_bytes(&upd).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(ulen), 0);
    let uf = decode_response_frame(rt.output()).unwrap();
    assert!(uf.patches.is_empty());
    assert!(uf.effects.iter().any(|e| matches!(
        e,
        EffectIntent::Fetch { actor_idx: 1, operation, body_json, .. }
            if operation == "sync_query" && body_json.contains("\"b\"")
    )));

    // SSR mount emits 0 chunks cleanly
    let mut rt_ssr = Runtime::new();
    rt_ssr.set_ssr_context(SsrContext::new());
    let len = rt_ssr.set_input_bytes(&wir).unwrap();
    assert_eq!(rt_ssr.load_program_for_actor_from_input(len, 1), 1);
    assert_eq!(rt_ssr.mount_ssr(), 0);
    let sf = decode_ssr_frame_with_profile(rt_ssr.output(), ValueProfile::Bounded).unwrap();
    assert!(sf.chunks.is_empty());
    assert_eq!(sf.effects.len(), 1);

    // Hydrate emits 0 patches cleanly
    let mut rt_hyd = Runtime::new();
    let len = rt_hyd.set_input_bytes(&wir).unwrap();
    assert_eq!(rt_hyd.load_program_for_actor_from_input(len, 1), 1);
    assert_eq!(rt_hyd.hydrate_prepare(), 0);
    assert_eq!(rt_hyd.hydrate(), 0);
    let hf = decode_response_frame(rt_hyd.output()).unwrap();
    assert!(hf.patches.is_empty());
}

#[test]
fn legacy_multi_actor_mode_is_unchanged_without_relay_effects() {
    let program = build_multi_actor_program();
    let full_wir = encode_program(&program);

    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&full_wir).unwrap();
    assert_eq!(rt.load_program_from_input(len), 3);
    assert_eq!(rt.mount(), 0);
    let mount_frame = decode_response_frame(rt.output()).unwrap();

    let post_listener = mount_frame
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
        .expect("post click listener");

    // In legacy mode, writing board.message directly updates BOTH writer and reader in-process
    // and emits ZERO RelayStoreWrite effects.
    let ev = encode_event_input(&EventInput::DomEvent {
        listener_id: post_listener,
        payload: EventPayload::None { mods: 0 },
    });
    let elen = rt.set_input_bytes(&ev).unwrap();
    assert_eq!(rt.dispatch_event_from_input(elen), 0);
    let post_frame = decode_response_frame(rt.output()).unwrap();
    let set_text_count = post_frame
        .patches
        .iter()
        .filter(|p| matches!(p, PatchOp::SetText { text, .. } if text == "updated from writer"))
        .count();
    assert_eq!(
        set_text_count, 2,
        "legacy multi-actor mode must update both writer and reader in-process"
    );
    assert!(
        !post_frame.effects.iter().any(|e| matches!(
            e,
            EffectIntent::RelayStoreWrite { .. } | EffectIntent::RelayInvalidate { .. }
        )),
        "legacy multi-actor mode must not emit relay intents"
    );
}

static C_ABI_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn c_abi_exports_work_end_to_end() {
    let _c_abi_guard = C_ABI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(actor_abi_version(), ABI_VERSION);
    let program = build_multi_actor_program();
    let full_wir = encode_program(&program);
    let sliced = slice_program_for_actor(&program, 1).unwrap();
    let sliced_wir = encode_program(&sliced);

    // Helper to copy bytes into GLOBAL_RUNTIME input buffer via C-ABI.
    let write_input = |bytes: &[u8]| -> u32 {
        let len = u32::try_from(bytes.len()).unwrap();
        let ptr = actor_input_ptr(len);
        assert_ne!(ptr, 0);
        // SAFETY: `actor_input_ptr(len)` returned a valid writable buffer of at least `len` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        }
        len
    };
    let read_output = || -> Vec<u8> {
        let len = actor_output_len() as usize;
        let ptr = actor_output_ptr();
        if len == 0 {
            return Vec::new();
        }
        assert_ne!(ptr, 0);
        // SAFETY: `actor_output_ptr()` + `actor_output_len()` reference valid output bytes.
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len).to_vec() }
    };

    assert_eq!(actor_dispose(), 0);

    // Test actor_load_program + actor_set_isolated_actor + mount + deliver_store_update + deliver_invalidation
    let slen = write_input(&sliced_wir);
    assert_eq!(actor_load_program(slen), 1);
    assert_eq!(actor_set_isolated_actor(1), 0);
    assert_eq!(actor_mount(), 0);
    let mf = decode_response_frame(&read_output()).unwrap();
    assert!(
        mf.patches
            .iter()
            .any(|p| matches!(p, PatchOp::MountRoot { actor_idx: 1, .. }))
    );

    let upd = encode_deliver_store_update(&StoreUpdateInput {
        store: "board".to_owned(),
        field: "message".to_owned(),
        relay_seq: 1,
        value_json: "\"via-c-abi\"".to_owned(),
    });
    let ulen = write_input(&upd);
    assert_eq!(actor_deliver_store_update(ulen), 0);
    let uf = decode_response_frame(&read_output()).unwrap();
    assert!(
        uf.patches
            .iter()
            .any(|p| matches!(p, PatchOp::SetText { text, .. } if text == "via-c-abi"))
    );

    let inv = encode_deliver_invalidation(&InvalidationInput {
        operation: "list_items".to_owned(),
        relay_seq: 2,
        is_late: false,
    });
    let ilen = write_input(&inv);
    assert_eq!(actor_deliver_invalidation(ilen), 0);
    let inf = decode_response_frame(&read_output()).unwrap();
    assert!(inf.effects.iter().any(|e| matches!(
        e,
        EffectIntent::Fetch { actor_idx: 1, operation, .. } if operation == "list_items"
    )));

    // Test actor_load_program_for_actor directly on multi-actor WIR
    let flen = write_input(&full_wir);
    assert_eq!(actor_load_program_for_actor(flen, 1), 1);
    assert_eq!(actor_mount(), 0);
    let mf2 = decode_response_frame(&read_output()).unwrap();
    assert!(mf2.patches.iter().any(|p| matches!(
        p,
        PatchOp::MountRoot { actor_idx: 1, actor_name, .. } if actor_name == "reader"
    )));

    assert_eq!(actor_dispose(), 0);
}

#[test]
fn stage4_review_remediations_schema_validation_relay_seq_write_only_and_doc_actor() {
    // 1. Write-only actor does NOT receive sibling fields from the store it writes.
    let mut write_only = empty_actor("write_only");
    write_only.uses = vec!["set_status".to_owned()];
    write_only.actions = vec![Action {
        name: "mark".to_owned(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec![],
        body: vec![Stmt::Invoke {
            capability: "set_status".to_owned(),
            store: "shared".to_owned(),
            field: "status".to_owned(),
            argument: lit_str("ready"),
        }],
    }];
    let mut reader = empty_actor("reader");
    reader.reads = vec!["shared".to_owned()];
    reader.view = vec![Node::Text {
        value: Expr::SrcData {
            store: "shared".to_owned(),
            field: "opt_num".to_owned(),
        },
    }];
    let prog = Program {
        data_stores: vec![DataStore {
            name: "shared".to_owned(),
            fields: vec![
                ("status".to_owned(), Value::Text("init".to_owned())),
                (
                    "admin_seed".to_owned(),
                    Value::Text("SECRET-SEED".to_owned()),
                ),
                ("opt_text".to_owned(), Value::Text("default".to_owned())),
                ("opt_num".to_owned(), Value::Null),
                ("payload".to_owned(), Value::Text("init".to_owned())),
            ],
        }],
        capabilities: vec![
            (
                "set_status".to_owned(),
                "shared".to_owned(),
                "status".to_owned(),
            ),
            (
                "peer_only_cap".to_owned(),
                "other".to_owned(),
                "secret".to_owned(),
            ),
        ],
        store_field_types: vec![vec![
            TypeSpec::Text,
            TypeSpec::Text,
            TypeSpec::Option(Box::new(TypeSpec::Text)),
            TypeSpec::Option(Box::new(TypeSpec::Number)),
            TypeSpec::Any,
        ]],
        actors: vec![write_only, reader],
        ..Program::default()
    };

    let wo_slice = slice_program_for_actor(&prog, 0).expect("write_only slice");
    assert!(
        wo_slice.data_stores.is_empty(),
        "write-only actor must not receive sibling fields in DataStore slice"
    );
    assert_eq!(wo_slice.capabilities.len(), 1);
    let wo_bytes = encode_program(&wo_slice);
    assert!(
        !wo_bytes
            .windows(b"SECRET-SEED".len())
            .any(|w| w == b"SECRET-SEED")
    );
    assert!(
        !wo_bytes
            .windows(b"peer_only_cap".len())
            .any(|w| w == b"peer_only_cap")
    );

    // 2. WIR1 v12 store_field_types: option<text> Some -> None & json succeed,
    //    null-initialized option<number> rejects text ("bad") without poisoning,
    //    and relay_seq monotonicity (0 rejected, stale <= last ignored) is enforced.
    let reader_slice = slice_program_for_actor(&prog, 1).expect("reader slice");
    let reader_bytes = encode_program(&reader_slice);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&reader_bytes).unwrap();
    assert_eq!(rt.load_program_from_input(len), 1);
    assert_eq!(rt.set_isolated_actor(1), 0);
    assert_eq!(rt.mount(), 0);

    // option<text> Some("default") -> None (null) succeeds!
    let opt_null = encode_deliver_store_update(&StoreUpdateInput {
        store: "shared".to_owned(),
        field: "opt_text".to_owned(),
        relay_seq: 1,
        value_json: "null".to_owned(),
    });
    let ul = rt.set_input_bytes(&opt_null).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(ul), 0);

    // json (TypeSpec::Any) Text -> Record succeeds!
    let json_rec = encode_deliver_store_update(&StoreUpdateInput {
        store: "shared".to_owned(),
        field: "payload".to_owned(),
        relay_seq: 2,
        value_json: r#"{"k":1}"#.to_owned(),
    });
    let ul = rt.set_input_bytes(&json_rec).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(ul), 0);

    // null-initialized option<number> rejects string "bad" (no type poison!) and still accepts 42!
    let bad_num = encode_deliver_store_update(&StoreUpdateInput {
        store: "shared".to_owned(),
        field: "opt_num".to_owned(),
        relay_seq: 3,
        value_json: "\"bad\"".to_owned(),
    });
    let ul = rt.set_input_bytes(&bad_num).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(ul), ERR_JSON_PARSE);

    let good_num = encode_deliver_store_update(&StoreUpdateInput {
        store: "shared".to_owned(),
        field: "opt_num".to_owned(),
        relay_seq: 3,
        value_json: "42".to_owned(),
    });
    let ul = rt.set_input_bytes(&good_num).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(ul), 0);

    // relay_seq == 0 fails closed with ERR_INVALID_TAG.
    let zero_seq = encode_deliver_store_update(&StoreUpdateInput {
        store: "shared".to_owned(),
        field: "opt_num".to_owned(),
        relay_seq: 0,
        value_json: "99".to_owned(),
    });
    let ul = rt.set_input_bytes(&zero_seq).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(ul), ERR_INVALID_TAG);

    // Stale relay_seq (2 <= 3) is ignored without overwriting 42.
    let stale_seq = encode_deliver_store_update(&StoreUpdateInput {
        store: "shared".to_owned(),
        field: "opt_num".to_owned(),
        relay_seq: 2,
        value_json: "99".to_owned(),
    });
    let ul = rt.set_input_bytes(&stale_seq).unwrap();
    assert_eq!(rt.deliver_store_update_from_input(ul), 0);
    let stale_frame = decode_response_frame(rt.output()).unwrap();
    assert!(
        stale_frame.patches.is_empty(),
        "stale relay_seq must not overwrite newer store state"
    );

    // 3. Isolated doc_call_from_input rejects mismatched actor_idx fail-closed.
    #[cfg(feature = "doc-engine")]
    {
        let wrong_actor_doc =
            br#"{"op":"document_parse","actor_idx":0,"source":"Hello","format":"markdown"}"#;
        let dl = rt.set_input_bytes(wrong_actor_doc).unwrap();
        assert_eq!(rt.doc_call_from_input(dl), ERR_INVALID_TAG);
        let right_actor_doc =
            br#"{"op":"document_parse","actor_idx":1,"source":"Hello","format":"markdown"}"#;
        let dl = rt.set_input_bytes(right_actor_doc).unwrap();
        assert_eq!(rt.doc_call_from_input(dl), 0);
    }
}

fn build_batch_reader_program(value_profile: ValueProfile) -> Program {
    let mut reader = empty_actor("reader");
    reader.reads = vec!["shared".to_owned()];
    reader.uses = vec!["query".to_owned()];
    reader.resources = vec![simple_resource(
        "items",
        "query",
        Expr::Record(vec![
            (
                "theme".to_owned(),
                Expr::SrcData {
                    store: "shared".to_owned(),
                    field: "theme".to_owned(),
                },
            ),
            (
                "count".to_owned(),
                Expr::SrcData {
                    store: "shared".to_owned(),
                    field: "count".to_owned(),
                },
            ),
        ]),
    )];
    reader.resource_order = vec!["items".to_owned()];
    reader.view = vec![
        Node::Element {
            tag: "span".to_owned(),
            attributes: vec![("id".to_owned(), "theme".to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: Expr::SrcData {
                    store: "shared".to_owned(),
                    field: "theme".to_owned(),
                },
            }],
        },
        Node::Element {
            tag: "span".to_owned(),
            attributes: vec![("id".to_owned(), "count".to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: Expr::SrcData {
                    store: "shared".to_owned(),
                    field: "count".to_owned(),
                },
            }],
        },
        Node::Element {
            tag: "span".to_owned(),
            attributes: vec![("id".to_owned(), "blob-len".to_owned())],
            binding: None,
            events: vec![],
            dynamic: vec![],
            children: vec![Node::Text {
                value: Expr::Length(Box::new(Expr::SrcData {
                    store: "shared".to_owned(),
                    field: "blob".to_owned(),
                })),
            }],
        },
    ];

    let mut peer = empty_actor("peer");
    peer.reads = vec!["secret_store".to_owned()];

    Program {
        value_profile,
        operations: vec![OperationSpec {
            name: "query".to_owned(),
            kind: OP_QUERY,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![
            DataStore {
                name: "shared".to_owned(),
                fields: vec![
                    ("theme".to_owned(), Value::Text("light".to_owned())),
                    ("count".to_owned(), Value::Num(0.0)),
                    ("blob".to_owned(), Value::Text(String::new())),
                ],
            },
            DataStore {
                name: "secret_store".to_owned(),
                fields: vec![("token".to_owned(), Value::Text("hidden".to_owned()))],
            },
        ],
        actors: vec![empty_actor("writer"), reader, peer],
        store_field_types: vec![
            vec![TypeSpec::Text, TypeSpec::Number, TypeSpec::Text],
            vec![TypeSpec::Text],
        ],
        ..Program::default()
    }
}

#[test]
fn batch_store_update_codec_roundtrip_bounds_and_profiles() {
    let updates = vec![
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"dark\"".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 2,
            value_json: "1".to_owned(),
        },
    ];

    let mut wire = encode_deliver_store_update_batch(&updates);
    assert_eq!(
        decode_deliver_store_update_batch(&wire),
        Ok(updates.clone())
    );

    // Trailing bytes rejected.
    wire.push(0xFF);
    assert_eq!(
        decode_deliver_store_update_batch(&wire),
        Err(ERR_TRAILING_BYTES)
    );
    wire.pop();

    // Truncated buffer rejected.
    wire.pop();
    assert_eq!(decode_deliver_store_update_batch(&wire), Err(ERR_TRUNCATED));
    assert_eq!(decode_deliver_store_update_batch(&[]), Err(ERR_TRUNCATED));

    // Empty batch (count == 0) rejected fail-closed.
    let empty_wire = encode_deliver_store_update_batch(&[]);
    assert_eq!(
        decode_deliver_store_update_batch(&empty_wire),
        Err(ERR_INVALID_TAG)
    );

    // Count > MAX_VEC_LEN rejected with ERR_LIMIT_EXCEEDED.
    let too_many = u32::try_from(MAX_VEC_LEN + 1).unwrap().to_le_bytes();
    assert_eq!(
        decode_deliver_store_update_batch(&too_many),
        Err(ERR_LIMIT_EXCEEDED)
    );

    // ValueProfile::Complete accepts >MAX_STR_BYTES value_json while Bounded rejects it.
    let big_inner = "a".repeat(MAX_STR_BYTES + 16);
    let big_json = format!("\"{big_inner}\"");
    let big_updates = vec![StoreUpdateInput {
        store: "shared".to_owned(),
        field: "theme".to_owned(),
        relay_seq: 1,
        value_json: big_json,
    }];
    let big_wire = encode_deliver_store_update_batch(&big_updates);
    assert_eq!(
        decode_deliver_store_update_batch(&big_wire),
        Err(ERR_LIMIT_EXCEEDED)
    );
    assert_eq!(
        decode_deliver_store_update_batch_with_profile(&big_wire, ValueProfile::Complete),
        Ok(big_updates)
    );
}

#[test]
fn deliver_store_update_batch_applies_atomically_with_single_fetch_and_render() {
    let prog = build_batch_reader_program(ValueProfile::Bounded);
    let wir = encode_program(&prog);

    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&wir).unwrap();
    assert_eq!(rt.load_program_for_actor_from_input(len, 1), 1);
    assert_eq!(rt.mount(), 0);
    let mount_frame = decode_response_frame(rt.output()).unwrap();
    let renders_after_mount = mount_frame.telemetry.renders_total;
    assert_eq!(renders_after_mount, 1);

    // Settle initial ("light", 0) fetch so the batch test observes strictly the batch's own effects.
    let init_fetch_id = mount_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                actor_idx: 1,
                operation,
                body_json,
                ..
            } if operation == "query"
                && body_json.contains("\"theme\":\"light\"")
                && body_json.contains("\"count\":0") =>
            {
                Some(*effect_id)
            }
            _ => None,
        })
        .expect("initial query fetch");
    let init_resp = encode_deliver_response(init_fetch_id, "[]");
    let rlen = rt.set_input_bytes(&init_resp).unwrap();
    assert_eq!(rt.deliver_response_from_input(rlen), 0);
    let settled_frame = decode_response_frame(rt.output()).unwrap();
    let renders_before_batch = settled_frame.telemetry.renders_total;

    // Multi-field batch [theme="dark" (seq=1), count=1 (seq=2)]:
    // Must emit ONLY ONE Fetch with ("dark", 1), ZERO intermediate ("dark", 0) fetch/cancel,
    // ZERO RelayStoreWrite echo, and ONLY ONE render frame!
    let batch = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"dark\"".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 2,
            value_json: "1".to_owned(),
        },
    ]);
    let (rc, out) = rt.deliver_store_update_batch(&batch);
    assert_eq!(rc, 0);
    let frame = decode_response_frame(&out).unwrap();
    assert_eq!(
        frame.telemetry.renders_total,
        renders_before_batch + 1,
        "batch must trigger exactly ONE render"
    );
    assert_eq!(
        frame.effects.len(),
        1,
        "batch must emit ONLY ONE effect (no intermediate fetch/cancel/echo): {:?}",
        frame.effects
    );
    match &frame.effects[0] {
        EffectIntent::Fetch {
            actor_idx,
            operation,
            body_json,
            ..
        } => {
            assert_eq!(*actor_idx, 1);
            assert_eq!(operation, "query");
            assert!(
                body_json.contains("\"theme\":\"dark\"") && body_json.contains("\"count\":1"),
                "expected combined (dark, 1) query body, got {body_json}"
            );
        }
        other => panic!("expected single Fetch effect, got {other:?}"),
    }
    let set_texts: Vec<&str> = frame
        .patches
        .iter()
        .filter_map(|p| match p {
            PatchOp::SetText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        set_texts.contains(&"dark"),
        "missing dark text patch: {set_texts:?}"
    );
    assert!(
        set_texts.contains(&"1"),
        "missing count=1 text patch: {set_texts:?}"
    );

    // Mixed stale + fresh batch: stale theme (seq=1 <= 1) is ignored while fresh count=2 (seq=3) applies.
    let mixed_batch = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"stale-theme\"".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 3,
            value_json: "2".to_owned(),
        },
    ]);
    let (rc2, out2) = rt.deliver_store_update_batch(&mixed_batch);
    assert_eq!(rc2, 0);
    let frame2 = decode_response_frame(&out2).unwrap();
    assert_eq!(frame2.telemetry.renders_total, renders_before_batch + 2);
    // In-flight ("dark", 1) fetch is cancelled once, and ONE new ("dark", 2) fetch is issued.
    let fetches2: Vec<&str> = frame2
        .effects
        .iter()
        .filter_map(|e| match e {
            EffectIntent::Fetch { body_json, .. } => Some(body_json.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(fetches2.len(), 1);
    assert!(
        fetches2[0].contains("\"theme\":\"dark\"") && fetches2[0].contains("\"count\":2"),
        "stale theme must not overwrite dark; got {}",
        fetches2[0]
    );

    // All-stale batch is a clean no-op: zero renders, zero patches, zero effects.
    let all_stale = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"ignored\"".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 3,
            value_json: "99".to_owned(),
        },
    ]);
    let (rc3, out3) = rt.deliver_store_update_batch(&all_stale);
    assert_eq!(rc3, 0);
    let frame3 = decode_response_frame(&out3).unwrap();
    assert_eq!(frame3.telemetry.renders_total, renders_before_batch + 2);
    assert!(frame3.patches.is_empty());
    assert!(frame3.effects.is_empty());

    // Multiple writes to the same field in one batch coalesce into ONE fetch and ONE render.
    let same_field_batch = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 4,
            value_json: "5".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 5,
            value_json: "6".to_owned(),
        },
    ]);
    let (rc4, out4) = rt.deliver_store_update_batch(&same_field_batch);
    assert_eq!(rc4, 0);
    let frame4 = decode_response_frame(&out4).unwrap();
    assert_eq!(frame4.telemetry.renders_total, renders_before_batch + 3);
    let fetches4: Vec<&str> = frame4
        .effects
        .iter()
        .filter_map(|e| match e {
            EffectIntent::Fetch { body_json, .. } => Some(body_json.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(fetches4.len(), 1);
    assert!(
        fetches4[0].contains("\"count\":6"),
        "expected final count=6 fetch, got {}",
        fetches4[0]
    );
}

#[test]
fn deliver_store_update_batch_rolls_back_atomically_on_any_failure() {
    let prog = build_batch_reader_program(ValueProfile::Bounded);
    let wir = encode_program(&prog);

    // Non-isolated (legacy) multi-actor runtime must reject batch delivery fail-closed.
    let mut legacy_rt = Runtime::new();
    let llen = legacy_rt.set_input_bytes(&wir).unwrap();
    assert_eq!(legacy_rt.load_program_from_input(llen), 3);
    assert_eq!(legacy_rt.mount(), 0);
    let probe_batch = encode_deliver_store_update_batch(&[StoreUpdateInput {
        store: "shared".to_owned(),
        field: "theme".to_owned(),
        relay_seq: 1,
        value_json: "\"dark\"".to_owned(),
    }]);
    let (lrc, lout) = legacy_rt.deliver_store_update_batch(&probe_batch);
    assert_eq!(lrc, ERR_INVALID_TAG);
    assert!(lout.is_empty());

    // Isolated reader starts at ("light", 0).
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&wir).unwrap();
    assert_eq!(rt.load_program_for_actor_from_input(len, 1), 1);
    assert_eq!(rt.mount(), 0);
    let mount_frame = decode_response_frame(rt.output()).unwrap();
    let renders_after_mount = mount_frame.telemetry.renders_total;

    // 1. Update 1 valid (theme="dark", seq=1), Update 2 fails schema validation (count="not-a-number")
    let bad_schema = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"dark\"".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 2,
            value_json: "\"not-a-number\"".to_owned(),
        },
    ]);
    let (rc, out) = rt.deliver_store_update_batch(&bad_schema);
    assert_eq!(rc, ERR_JSON_PARSE);
    assert!(out.is_empty());

    // 2. Update 1 valid (theme="dark", seq=1), Update 2 has relay_seq == 0
    let zero_seq = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"dark\"".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 0,
            value_json: "1".to_owned(),
        },
    ]);
    let (rc, out) = rt.deliver_store_update_batch(&zero_seq);
    assert_eq!(rc, ERR_INVALID_TAG);
    assert!(out.is_empty());

    // 3. Update 1 valid (theme="dark", seq=1), Update 2 targets unauthorized store ("secret_store")
    let unauth = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"dark\"".to_owned(),
        },
        StoreUpdateInput {
            store: "secret_store".to_owned(),
            field: "token".to_owned(),
            relay_seq: 2,
            value_json: "\"pwn\"".to_owned(),
        },
    ]);
    let (rc, out) = rt.deliver_store_update_batch(&unauth);
    assert_eq!(rc, ERR_INVALID_TAG);
    assert!(out.is_empty());

    // 4. Update 1 valid (theme="dark", seq=1), Update 2 targets unknown field
    let bad_field = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"dark\"".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "nonexistent".to_owned(),
            relay_seq: 2,
            value_json: "1".to_owned(),
        },
    ]);
    let (rc, out) = rt.deliver_store_update_batch(&bad_field);
    assert_eq!(rc, ERR_INVALID_TAG);
    assert!(out.is_empty());

    // Verify complete rollback: state is still ("light", 0), renders_total unchanged,
    // AND theme's relay_seq watermark was NOT advanced (so seq=1 is still accepted!).
    let verify_count_only = encode_deliver_store_update_batch(&[StoreUpdateInput {
        store: "shared".to_owned(),
        field: "count".to_owned(),
        relay_seq: 1,
        value_json: "7".to_owned(),
    }]);
    let (rc, out) = rt.deliver_store_update_batch(&verify_count_only);
    assert_eq!(rc, 0);
    let verify_frame = decode_response_frame(&out).unwrap();
    assert_eq!(
        verify_frame.telemetry.renders_total,
        renders_after_mount + 1,
        "failed batches must not have incremented renders_total"
    );
    let fetch_body = verify_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch { body_json, .. } => Some(body_json.as_str()),
            _ => None,
        })
        .expect("query fetch after count=7");
    assert!(
        fetch_body.contains("\"theme\":\"light\"") && fetch_body.contains("\"count\":7"),
        "theme must have rolled back to light; got {fetch_body}"
    );

    // Delivering theme="dark" with seq=1 must succeed (proving seq watermark rolled back too).
    let apply_theme_seq1 = encode_deliver_store_update_batch(&[StoreUpdateInput {
        store: "shared".to_owned(),
        field: "theme".to_owned(),
        relay_seq: 1,
        value_json: "\"dark\"".to_owned(),
    }]);
    let (rc, out) = rt.deliver_store_update_batch(&apply_theme_seq1);
    assert_eq!(rc, 0);
    let applied_frame = decode_response_frame(&out).unwrap();
    assert!(applied_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "dark"
    )));
}

#[test]
fn c_abi_deliver_store_update_batch_and_complete_profile_work_end_to_end() {
    let _c_abi_guard = C_ABI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(actor_abi_version(), ABI_VERSION);
    let prog = build_batch_reader_program(ValueProfile::Complete);
    let full_wir = encode_program(&prog);

    let write_input = |bytes: &[u8]| -> u32 {
        let len = u32::try_from(bytes.len()).unwrap();
        let ptr = actor_input_ptr(len);
        assert_ne!(ptr, 0);
        // SAFETY: `actor_input_ptr(len)` returned a valid writable buffer of at least `len` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        }
        len
    };
    let read_output = || -> Vec<u8> {
        let len = actor_output_len() as usize;
        let ptr = actor_output_ptr();
        if len == 0 {
            return Vec::new();
        }
        assert_ne!(ptr, 0);
        // SAFETY: `actor_output_ptr()` + `actor_output_len()` reference valid output bytes.
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len).to_vec() }
    };

    assert_eq!(actor_dispose(), 0);
    let flen = write_input(&full_wir);
    assert_eq!(actor_load_program_for_actor(flen, 1), 1);
    assert_eq!(actor_mount(), 0);
    let mf = decode_response_frame(&read_output()).unwrap();
    let renders_after_mount = mf.telemetry.renders_total;

    // Failed batch via C-ABI rolls back atomically.
    let bad_batch = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"dark\"".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 2,
            value_json: "\"bad\"".to_owned(),
        },
    ]);
    let blen = write_input(&bad_batch);
    assert_eq!(actor_deliver_store_update_batch(blen), ERR_JSON_PARSE);
    assert!(read_output().is_empty());

    // Valid multi-field batch via C-ABI commits both fields in ONE render + ONE fetch.
    let ok_batch = encode_deliver_store_update_batch(&[
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "theme".to_owned(),
            relay_seq: 1,
            value_json: "\"dark\"".to_owned(),
        },
        StoreUpdateInput {
            store: "shared".to_owned(),
            field: "count".to_owned(),
            relay_seq: 2,
            value_json: "1".to_owned(),
        },
    ]);
    let blen = write_input(&ok_batch);
    assert_eq!(actor_deliver_store_update_batch(blen), 0);
    let bf = decode_response_frame(&read_output()).unwrap();
    assert_eq!(bf.telemetry.renders_total, renders_after_mount + 1);
    let fetches: Vec<&str> = bf
        .effects
        .iter()
        .filter_map(|e| match e {
            EffectIntent::Fetch {
                actor_idx: 1,
                operation,
                body_json,
                ..
            } if operation == "query" => Some(body_json.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(fetches.len(), 1);
    assert!(
        fetches[0].contains("\"theme\":\"dark\"") && fetches[0].contains("\"count\":1"),
        "expected combined (dark, 1) fetch via C-ABI, got {}",
        fetches[0]
    );
    assert!(
        !bf.effects
            .iter()
            .any(|e| matches!(e, EffectIntent::RelayStoreWrite { .. })),
        "batch delivery must never echo RelayStoreWrite"
    );

    // ValueProfile::Complete accepts >MAX_STR_BYTES store value through C-ABI batch delivery.
    let big_text = "x".repeat(MAX_STR_BYTES + 32);
    let expected_len = big_text.len().to_string();
    let big_batch = encode_deliver_store_update_batch(&[StoreUpdateInput {
        store: "shared".to_owned(),
        field: "blob".to_owned(),
        relay_seq: 3,
        value_json: format!("\"{big_text}\""),
    }]);
    let big_len = write_input(&big_batch);
    assert_eq!(actor_deliver_store_update_batch(big_len), 0);
    let big_frame =
        decode_response_frame_with_profile(&read_output(), ValueProfile::Complete).unwrap();
    assert!(big_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == &expected_len
    )));

    assert_eq!(actor_dispose(), 0);
}
