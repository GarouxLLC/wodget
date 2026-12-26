use flow_lower_checked::actor::{lower_derived, lower_stmt, CoreStmt, StmtArena};
use flow_lower_checked::compose::verify_lowered_exclusion;
use flow_lower_checked::expr::{lower_expr, CoreExpr, ExprArena, LowerBuilder, UserFn};
use flow_lower_checked::model::{
    compatible, fact_equal, transfer, transfer_step, Fact, Seed, Segment, Step,
};
use flow_lower_checked::resolve::{
    port_role, resolve_sink_endpoint, resolve_source_endpoint, walk_type_path, CoreType,
    EffectEntry, LifecyclePort, OperationKind, PlaceTable, PortEntry, PortRole, RequestEntry,
    SinkEndpoint, SinkProbe, SinkResolution, SiteEntry, SourceEndpoint, SourceResolution,
    TypeTable, WalkError, WalkResult, OPTION_SOME_VARIANT,
};

fn has_edge(builder: &LowerBuilder, from: usize, to: usize, steps: &[Step]) -> bool {
    builder
        .edges
        .iter()
        .any(|e| e.from == from && e.to == to && e.steps.as_slice() == steps)
}

#[test]
fn model_transfer_and_compatibility_laws() {
    let f = Fact {
        seed: 0,
        path: vec![Segment::Field(1), Segment::Each],
        control: false,
    };
    let sel_ok = transfer_step(
        Fact {
            seed: 0,
            path: vec![Segment::Field(1), Segment::Each],
            control: false,
        },
        Step::Select(Segment::Field(1)),
    )
    .expect("matching field select succeeds");
    assert_eq!(sel_ok.path, vec![Segment::Each]);
    assert!(
        transfer_step(
            Fact {
                seed: 0,
                path: vec![Segment::Field(1)],
                control: false,
            },
            Step::Select(Segment::Field(2)),
        )
        .is_none(),
        "disjoint field select drops fact"
    );
    let cross_kind = transfer_step(
        Fact {
            seed: 0,
            path: vec![Segment::Field(1)],
            control: false,
        },
        Step::Select(Segment::Each),
    )
    .expect("cross-kind select widens conservatively");
    assert!(cross_kind.path.is_empty());

    // 12-segment wrap widening cap.
    let deep = Fact {
        seed: 3,
        path: (0..12).map(Segment::Field).collect(),
        control: false,
    };
    let wrapped = transfer_step(deep, Step::Wrap(Segment::Field(99))).unwrap();
    assert_eq!(wrapped.path.len(), 12);
    assert_eq!(wrapped.path[0], Segment::Field(99));
    assert_eq!(wrapped.path[11], Segment::Field(10));

    // Whole rejects non-empty paths, accepts empty paths.
    assert!(transfer_step(
        Fact {
            seed: 0,
            path: vec![Segment::Field(1)],
            control: false,
        },
        Step::Whole,
    )
    .is_none());
    let ctrl = transfer(f, &vec![Step::Control]).unwrap();
    assert!(ctrl.control && ctrl.path.is_empty());
    let flat = transfer(
        Fact {
            seed: 1,
            path: vec![Segment::Field(7)],
            control: false,
        },
        &vec![Step::Flatten],
    )
    .unwrap();
    assert!(!flat.control && flat.path.is_empty());
    assert!(fact_equal(&flat, &flat));

    // Compatibility checks.
    assert!(compatible(
        &vec![Segment::Field(1)],
        &vec![Segment::Field(1), Segment::Each]
    ));
    assert!(!compatible(
        &vec![Segment::Field(1)],
        &vec![Segment::Field(2)]
    ));
    assert!(compatible(&vec![Segment::Field(1)], &vec![Segment::Each]));
}

#[test]
fn expr_lowering_covers_all_constructs_and_parallel_let() {
    // Nodes: 0 = secret_a, 1 = secret_b, 2 = list_src, 3 = variant_src
    let arena = ExprArena {
        exprs: vec![
            CoreExpr::Source(0), // 0
            CoreExpr::Source(1), // 1
            CoreExpr::Binary {
                op: 1,
                left: 0,
                right: 1,
            }, // 2
            CoreExpr::Unary { op: 1, operand: 0 }, // 3
            CoreExpr::If(0, 1, 2), // 4
            CoreExpr::Length(2), // 5
            CoreExpr::Record(vec![(10, 0), (11, 1)]), // 6
            CoreExpr::Field(6, 10), // 7
            CoreExpr::List(vec![0, 1]), // 8
            CoreExpr::Source(3), // 9
            CoreExpr::Local(100), // 10 (payload_var)
            CoreExpr::Literal(7), // 11
            CoreExpr::Match {
                scrutinee: 9,
                variant_id: 4,
                payload_var: 100,
                arm_body: 10,
                fallback_body: 11,
            }, // 12
            // Parallel Let test: outer env has x(1)=node 0;
            // bindings: [(1, Source(1)), (2, Local(1))], body: Local(2).
            // Parallel semantics mean binding 2 MUST resolve Local(1) to outer node 0, NOT node 1!
            CoreExpr::Local(1), // 13
            CoreExpr::Local(2), // 14
            CoreExpr::Let {
                bindings: vec![(1, 1), (2, 13)],
                body: 14,
            }, // 15
            // UserCall test: fn 0 adds param 50 and param 51.
            CoreExpr::Local(50), // 16
            CoreExpr::Local(51), // 17
            CoreExpr::Binary {
                op: 2,
                left: 16,
                right: 17,
            }, // 18 (fn 0 body)
            CoreExpr::UserCall {
                fn_id: 0,
                args: vec![0, 1],
            }, // 19
            // Fold / Transform / PairTransform / Call
            CoreExpr::Source(2), // 20 (list_src)
            CoreExpr::Local(60), // 21 (acc)
            CoreExpr::Local(61), // 22 (item)
            CoreExpr::Binary {
                op: 3,
                left: 21,
                right: 22,
            }, // 23 (fold body)
            CoreExpr::Fold {
                items: 20,
                init: 0,
                acc_var: 60,
                item_var: 61,
                body: 23,
            }, // 24
            CoreExpr::Transform {
                items: 20,
                item_var: 61,
                body: 22,
            }, // 25
            CoreExpr::PairTransform {
                items: 20,
                other: 8,
                a_var: 60,
                b_var: 61,
                body: 23,
            }, // 26
            CoreExpr::Call {
                op: 1,
                args: vec![0, 1],
            }, // 27
            // Distinct Binary operator IDs on identical operands (op=10 vs op=11).
            CoreExpr::Binary {
                op: 10,
                left: 0,
                right: 1,
            }, // 28
            CoreExpr::Binary {
                op: 11,
                left: 0,
                right: 1,
            }, // 29
        ],
        fns: vec![UserFn {
            params: vec![50, 51],
            body: 18,
        }],
    };

    let mut builder = LowerBuilder::new(4, 512);
    let env = vec![(1, 0)];

    // Parallel Let must return outer node 0 for Local(2) (bound to outer Local(1)).
    let let_out = lower_expr(&arena, &mut builder, &env, 15, 4);
    assert!(!builder.overflow);
    assert_eq!(
        let_out, 0,
        "parallel Let must evaluate bindings in outer env"
    );

    // Record + Field.
    let field_out = lower_expr(&arena, &mut builder, &env, 7, 4);
    assert!(!builder.overflow);
    assert!(builder
        .edges
        .iter()
        .any(|e| e.to == field_out && e.steps == vec![Step::Select(Segment::Field(10))]));

    // If, Match, UserCall, Fold, Transform, PairTransform, Call, Binary, Unary, Length.
    for expr_id in [2, 3, 4, 5, 8, 12, 19, 24, 25, 26, 27] {
        let out = lower_expr(&arena, &mut builder, &env, expr_id, 4);
        assert!(!builder.overflow, "expr {expr_id} should lower cleanly");
        assert!(out < builder.nodes);
    }

    // Distinct operator IDs on identical Binary operands remain distinct IR values
    // while both lower with covering Flatten edges from both operands.
    assert_ne!(arena.exprs[28], arena.exprs[29]);
    let bin_op10 = lower_expr(&arena, &mut builder, &env, 28, 4);
    let bin_op11 = lower_expr(&arena, &mut builder, &env, 29, 4);
    assert!(!builder.overflow);
    assert_ne!(bin_op10, bin_op11);
    assert!(has_edge(&builder, 0, bin_op10, &[Step::Flatten]));
    assert!(has_edge(&builder, 1, bin_op10, &[Step::Flatten]));
    assert!(has_edge(&builder, 0, bin_op11, &[Step::Flatten]));
    assert!(has_edge(&builder, 1, bin_op11, &[Step::Flatten]));

    // Zero call fuel on UserCall must fail closed via sticky overflow.
    let mut no_fuel_builder = LowerBuilder::new(4, 128);
    let _ = lower_expr(&arena, &mut no_fuel_builder, &env, 19, 0);
    assert!(no_fuel_builder.overflow);
}

#[test]
fn lower_builder_overflow_is_sticky() {
    let mut b = LowerBuilder::new(4, 1);
    b.emit_edge(0, 1, vec![]);
    assert!(!b.overflow);
    b.emit_edge(1, 2, vec![]);
    assert!(b.overflow, "second edge exceeds edge_limit=1");
    let _ = b.alloc_node();
    assert!(b.overflow, "overflow stays sticky after alloc_node");
    let arena = ExprArena {
        exprs: vec![CoreExpr::Literal(1)],
        fns: vec![],
    };
    let _ = lower_expr(&arena, &mut b, &vec![], 0, 1);
    assert!(b.overflow, "overflow stays sticky after lower_expr");
}

#[test]
fn actor_two_pass_awaiting_for_closes_cross_iteration_pc_and_records_ungranted() {
    // Nodes:
    // 0: items_src
    // 1: state_node
    // 2: op_request_node
    // 3: op_port_node
    // 4: store_node
    // 5: derived_node
    // 6: lost_node
    // 7: ungranted_req_node
    // 8: target_req_node
    let arena = StmtArena {
        exprs: ExprArena {
            exprs: vec![
                CoreExpr::Source(0), // 0: items
                CoreExpr::Local(10), // 1: loop item
                CoreExpr::Source(1), // 2: state_node read
            ],
            fns: vec![],
        },
        stmts: vec![
            // 0: Set state_node.field(9) = item
            CoreStmt::Set {
                state_node: 1,
                expr: 1,
                field_path: vec![9],
            },
            // 1: Await(cap 42) -> pushes op_port_node(3) into pc
            CoreStmt::Await {
                cap_id: 42,
                op_request_node: 2,
                op_port_node: 3,
                arg_expr: 1,
                granted: true,
            },
            // 2: Seq([0, 1]) (Set BEFORE Await in body)
            CoreStmt::Seq(vec![0, 1]),
            // 3: Awaiting For loop over items(0) with body Seq(2)
            CoreStmt::For {
                items_expr: 0,
                item_var: 10,
                awaiting: true,
                body: 2,
            },
            // 4: Ungranted InvokeStoreWrite (cap 77)
            CoreStmt::InvokeStoreWrite {
                cap_id: 77,
                req_node: 7,
                store_node: 4,
                arg_expr: 2,
                field_path: vec![3],
                granted: false,
            },
            // 5: UnknownWrite -> lost_node(6)
            CoreStmt::UnknownWrite { expr: 2 },
            // 6: Granted Invalidate
            CoreStmt::Invalidate {
                cap_id: 55,
                op_port_node: 3,
                target_req_node: 8,
                granted: true,
            },
        ],
    };

    let mut builder = LowerBuilder::new(9, 256);
    let mut pc = Vec::new();
    let awaited = lower_stmt(&arena, &mut builder, &vec![], &mut pc, 6, 3, 2);
    assert!(!builder.overflow);
    assert!(awaited);
    assert!(pc.contains(&3), "await port node must be in post-loop pc");
    // Pass 2 of awaiting For MUST have emitted Control + Wrap(Field(9)) from op_port_node(3)
    // to state_node(1), even though Set preceded Await in source order!
    assert!(
        has_edge(
            &builder,
            3,
            1,
            &[Step::Control, Step::Wrap(Segment::Field(9))],
        ),
        "cross-iteration pc edge from op_port_node(3) to state_node(1) must exist"
    );

    // Ungranted store write must record cap_id 77 fail-closed.
    let _ = lower_stmt(&arena, &mut builder, &vec![], &mut pc, 6, 4, 2);
    assert_eq!(builder.ungranted, vec![77]);

    // UnknownWrite must emit edge to lost_node(6) and preserve sticky ungranted.
    let _ = lower_stmt(&arena, &mut builder, &vec![], &mut pc, 6, 5, 2);
    assert!(has_edge(&builder, 1, 6, &[]));
    assert_eq!(builder.ungranted, vec![77]);

    // Invalidate emits control edge op_port_node(3) -> target_req_node(8).
    let _ = lower_stmt(&arena, &mut builder, &vec![], &mut pc, 6, 6, 2);
    assert!(has_edge(&builder, 3, 8, &[Step::Control]));

    // Derived lowering emits value + pc edges.
    lower_derived(&arena.exprs, &mut builder, &vec![], &pc, 5, 2, 2);
    assert!(!builder.overflow);
    assert!(has_edge(&builder, 1, 5, &[]));
    assert!(has_edge(&builder, 3, 5, &[Step::Control]));
}

#[test]
fn resolve_port_role_and_type_path_walking_and_multi_actor_completeness() {
    // Exhaustive port_role checks matching src/flow_contract/vocabulary.rs.
    let all_kinds = [
        OperationKind::Query,
        OperationKind::Mutation,
        OperationKind::Stream,
        OperationKind::View,
        OperationKind::StoreWrite,
    ];
    for kind in all_kinds {
        assert_eq!(port_role(kind, LifecyclePort::Request), PortRole::Sink);
    }
    assert_eq!(
        port_role(OperationKind::Query, LifecyclePort::Result),
        PortRole::Source { fields: true }
    );
    assert_eq!(
        port_role(OperationKind::Mutation, LifecyclePort::Result),
        PortRole::Source { fields: true }
    );
    assert_eq!(
        port_role(OperationKind::Stream, LifecyclePort::Item),
        PortRole::Source { fields: true }
    );
    assert_eq!(
        port_role(OperationKind::Stream, LifecyclePort::Terminal),
        PortRole::Source { fields: false }
    );
    assert_eq!(
        port_role(OperationKind::Query, LifecyclePort::Error),
        PortRole::Source { fields: false }
    );
    assert_eq!(
        port_role(OperationKind::Query, LifecyclePort::Cleanup),
        PortRole::NotSelectable
    );
    assert_eq!(
        port_role(OperationKind::View, LifecyclePort::Result),
        PortRole::Absent
    );
    assert_eq!(
        port_role(OperationKind::StoreWrite, LifecyclePort::Error),
        PortRole::Absent
    );

    // Type table:
    // 0: Prim
    // 1: Union([(7, 0)])
    // 2: Option(1)
    // 3: List(2)
    // 4: Record([(1, 3), (2, 0)])
    // 5: Record([(9, 5), (10, 0)]) (direct self-recursion)
    // 6: Record([(11, 7), (12, 0)]) (mutual recursion A -> B)
    // 7: Option(8)
    // 8: List(6) (mutual recursion B -> A via Option<List<A>>)
    let types = TypeTable {
        types: vec![
            CoreType::Prim,
            CoreType::Union(vec![(7, 0)]),
            CoreType::Option(1),
            CoreType::List(2),
            CoreType::Record(vec![(1, 3), (2, 0)]),
            CoreType::Record(vec![(9, 5), (10, 0)]),
            CoreType::Record(vec![(11, 7), (12, 0)]),
            CoreType::Option(8),
            CoreType::List(6),
        ],
        max_depth: 8,
    };

    let valid_path = vec![
        Segment::Field(1),
        Segment::Each,
        Segment::Variant(OPTION_SOME_VARIANT),
        Segment::Variant(7),
    ];
    assert_eq!(walk_type_path(&types, 4, &valid_path), WalkResult::Ok(0));
    assert_eq!(
        walk_type_path(&types, 4, &vec![Segment::Field(99)]),
        WalkResult::Err(WalkError::UnknownField)
    );
    assert_eq!(
        walk_type_path(&types, 0, &vec![Segment::Field(1)]),
        WalkResult::Err(WalkError::PathNotTraversable)
    );
    // Direct self-recursion traverses finite paths within max_depth without CycleDetected.
    assert_eq!(
        walk_type_path(&types, 5, &vec![Segment::Field(9), Segment::Field(9)]),
        WalkResult::Ok(5)
    );
    assert_eq!(
        walk_type_path(
            &types,
            5,
            &vec![Segment::Field(9), Segment::Field(9), Segment::Field(10)],
        ),
        WalkResult::Ok(0)
    );
    // Mutual recursion through Option<List<A>> traverses multiple cycles cleanly.
    let mutual_path = vec![
        Segment::Field(11),
        Segment::Variant(OPTION_SOME_VARIANT),
        Segment::Each,
        Segment::Field(11),
        Segment::Variant(OPTION_SOME_VARIANT),
        Segment::Each,
        Segment::Field(12),
    ];
    assert_eq!(walk_type_path(&types, 6, &mutual_path), WalkResult::Ok(0));
    // Exceeding max_depth fails cleanly with DepthExceeded.
    assert_eq!(
        walk_type_path(&types, 5, &vec![Segment::Field(9); 9]),
        WalkResult::Err(WalkError::DepthExceeded)
    );
    // Out-of-bounds root or target type fails cleanly with OutOfBoundsType.
    assert_eq!(
        walk_type_path(&types, 99, &vec![]),
        WalkResult::Err(WalkError::OutOfBoundsType)
    );

    let places = PlaceTable {
        sites: vec![
            SiteEntry {
                site_id: 10,
                node: 1,
            },
            SiteEntry {
                site_id: 10,
                node: 2,
            },
        ],
        ports: vec![
            PortEntry {
                actor_id: 0,
                cap_id: 20,
                kind: OperationKind::Query,
                port: LifecyclePort::Result,
                node: 5,
                root_ty: 4,
            },
            PortEntry {
                actor_id: 1,
                cap_id: 20,
                kind: OperationKind::Query,
                port: LifecyclePort::Result,
                node: 6,
                root_ty: 4,
            },
            PortEntry {
                actor_id: 0,
                cap_id: 20,
                kind: OperationKind::Query,
                port: LifecyclePort::Error,
                node: 7,
                root_ty: 0,
            },
        ],
        requests: vec![
            RequestEntry {
                actor_id: 0,
                cap_id: 30,
                kind: OperationKind::Mutation,
                node: 8,
                root_ty: 4,
            },
            RequestEntry {
                actor_id: 1,
                cap_id: 30,
                kind: OperationKind::Mutation,
                node: 9,
                root_ty: 4,
            },
        ],
        effects: vec![EffectEntry {
            effect_id: 40,
            node: 10,
        }],
    };

    // Multi-site user input completeness + unseen.
    assert_eq!(
        resolve_source_endpoint(&places, &types, &SourceEndpoint::UserInput { site_id: 10 }),
        SourceResolution::Resolved(vec![
            Seed {
                node: 1,
                path: vec![],
            },
            Seed {
                node: 2,
                path: vec![],
            },
        ])
    );
    assert_eq!(
        resolve_source_endpoint(&places, &types, &SourceEndpoint::UserInput { site_id: 99 }),
        SourceResolution::Unseen
    );

    // Multi-actor capability result completeness.
    assert_eq!(
        resolve_source_endpoint(
            &places,
            &types,
            &SourceEndpoint::CapabilityResult {
                cap_id: 20,
                port: LifecyclePort::Result,
                path: vec![Segment::Field(2)],
            }
        ),
        SourceResolution::Resolved(vec![
            Seed {
                node: 5,
                path: vec![Segment::Field(2)],
            },
            Seed {
                node: 6,
                path: vec![Segment::Field(2)],
            },
        ])
    );

    // Field path on Error port (fields: false) is rejected.
    assert_eq!(
        resolve_source_endpoint(
            &places,
            &types,
            &SourceEndpoint::CapabilityResult {
                cap_id: 20,
                port: LifecyclePort::Error,
                path: vec![Segment::Field(2)],
            }
        ),
        SourceResolution::Rejected
    );

    // Multi-actor capability argument sink completeness + HostEffect.
    assert_eq!(
        resolve_sink_endpoint(
            &places,
            &types,
            &SinkEndpoint::CapabilityArgument {
                cap_id: 30,
                path: vec![Segment::Field(2)],
            }
        ),
        SinkResolution::Resolved(vec![
            SinkProbe {
                node: 8,
                path: vec![Segment::Field(2)],
            },
            SinkProbe {
                node: 9,
                path: vec![Segment::Field(2)],
            },
        ])
    );
    assert_eq!(
        resolve_sink_endpoint(&places, &types, &SinkEndpoint::HostEffect { effect_id: 40 }),
        SinkResolution::Resolved(vec![SinkProbe {
            node: 10,
            path: vec![],
        }])
    );
}

#[test]
fn compose_verify_lowered_exclusion_accepts_disjoint_field_and_rejects_leaks_and_failures() {
    // Lower: sink_node(2) receives Record { 0: secret(0), 1: public(1) }.
    // Probe: sink_node(2) at Field(1) — disjoint from secret at Field(0)!
    let arena = ExprArena {
        exprs: vec![
            CoreExpr::Source(0),                    // 0: secret
            CoreExpr::Source(1),                    // 1: public
            CoreExpr::Record(vec![(0, 0), (1, 1)]), // 2: record
        ],
        fns: vec![],
    };
    let mut builder = LowerBuilder::new(2, 64);
    let rec_node = lower_expr(&arena, &mut builder, &vec![], 2, 1);
    assert!(!builder.overflow);
    assert_eq!(rec_node, 2);
    assert_eq!(builder.nodes, 3);

    let seeds = vec![Seed {
        node: 0,
        path: vec![],
    }];
    let roots = vec![2];
    let slice = vec![true, true, true];
    let held = vec![
        vec![Fact {
            seed: 0,
            path: vec![],
            control: false,
        }],
        vec![],
        vec![Fact {
            seed: 0,
            path: vec![Segment::Field(0)],
            control: false,
        }],
    ];

    // Disjoint probe Field(1) is excluded.
    assert!(verify_lowered_exclusion(
        &builder,
        &seeds,
        &roots,
        &slice,
        &held,
        2,
        &vec![Segment::Field(1)],
    ));

    // Compatible probe Field(0) is NOT excluded.
    assert!(!verify_lowered_exclusion(
        &builder,
        &seeds,
        &roots,
        &slice,
        &held,
        2,
        &vec![Segment::Field(0)],
    ));

    // Whole-value probe [] is NOT excluded.
    assert!(!verify_lowered_exclusion(
        &builder,
        &seeds,
        &roots,
        &slice,
        &held,
        2,
        &vec![],
    ));

    // Non-empty ungranted causes fail-closed rejection.
    builder.record_ungranted(99);
    assert!(!verify_lowered_exclusion(
        &builder,
        &seeds,
        &roots,
        &slice,
        &held,
        2,
        &vec![Segment::Field(1)],
    ));

    // Overflow causes fail-closed rejection.
    builder.ungranted.clear();
    builder.overflow = true;
    assert!(!verify_lowered_exclusion(
        &builder,
        &seeds,
        &roots,
        &slice,
        &held,
        2,
        &vec![Segment::Field(1)],
    ));

    // Unclosed slice causes rejection.
    builder.overflow = false;
    let bad_slice = vec![false, true, true];
    assert!(!verify_lowered_exclusion(
        &builder,
        &seeds,
        &roots,
        &bad_slice,
        &held,
        2,
        &vec![Segment::Field(1)],
    ));

    // Unclosed solution (missing propagated fact at node 2) causes rejection.
    let bad_held = vec![
        vec![Fact {
            seed: 0,
            path: vec![],
            control: false,
        }],
        vec![],
        vec![],
    ];
    assert!(!verify_lowered_exclusion(
        &builder,
        &seeds,
        &roots,
        &slice,
        &bad_held,
        2,
        &vec![Segment::Field(1)],
    ));
}

#[test]
fn walk_type_path_scales_independently_of_large_recursive_schema_size() {
    // Build a 4,096-entry TypeTable containing direct and mutual recursive cycles.
    let mut types = Vec::with_capacity(4096);
    types.push(CoreType::Prim); // 0
    types.push(CoreType::Record(vec![(1, 2), (2, 0)])); // 1: Node { next: Option<Node>, val: Prim }
    types.push(CoreType::Option(1)); // 2: Option<Node>
    types.push(CoreType::Record(vec![(3, 4), (4, 0)])); // 3: A { b: List<B>, leaf: Prim }
    types.push(CoreType::List(5)); // 4: List<B>
    types.push(CoreType::Record(vec![(5, 3)])); // 5: B { a: A }
    for i in 6..4096 {
        types.push(CoreType::Record(vec![(100 + i, 0)]));
    }
    let table = TypeTable {
        types,
        max_depth: 32,
    };

    let direct_path = vec![
        Segment::Field(1),
        Segment::Variant(OPTION_SOME_VARIANT),
        Segment::Field(1),
        Segment::Variant(OPTION_SOME_VARIANT),
        Segment::Field(1),
        Segment::Variant(OPTION_SOME_VARIANT),
        Segment::Field(2),
    ];
    let mutual_path = vec![
        Segment::Field(3),
        Segment::Each,
        Segment::Field(5),
        Segment::Field(3),
        Segment::Each,
        Segment::Field(5),
        Segment::Field(4),
    ];
    let invalid_path = vec![
        Segment::Field(1),
        Segment::Variant(OPTION_SOME_VARIANT),
        Segment::Field(999),
    ];

    // 2,000 walks over the 4,096-node schema complete without per-walk schema allocations
    // (previously O(|TypeTable|) = 4,096-byte Vec<bool> per walk).
    for _ in 0..2000 {
        assert_eq!(walk_type_path(&table, 1, &direct_path), WalkResult::Ok(0));
        assert_eq!(walk_type_path(&table, 3, &mutual_path), WalkResult::Ok(0));
        assert_eq!(
            walk_type_path(&table, 1, &invalid_path),
            WalkResult::Err(WalkError::UnknownField)
        );
    }

    // Multi-actor resolution over 64 actors sharing a recursive capability preserves exact bijection.
    let mut ports = Vec::with_capacity(64);
    let mut requests = Vec::with_capacity(64);
    for actor_id in 0..64 {
        ports.push(PortEntry {
            actor_id,
            cap_id: 7,
            kind: OperationKind::Query,
            port: LifecyclePort::Result,
            node: 100 + actor_id,
            root_ty: 1,
        });
        requests.push(RequestEntry {
            actor_id,
            cap_id: 7,
            kind: OperationKind::Query,
            node: 200 + actor_id,
            root_ty: 3,
        });
    }
    let places = PlaceTable {
        sites: vec![],
        ports,
        requests,
        effects: vec![],
    };
    let SourceResolution::Resolved(seeds) = resolve_source_endpoint(
        &places,
        &table,
        &SourceEndpoint::CapabilityResult {
            cap_id: 7,
            port: LifecyclePort::Result,
            path: direct_path.clone(),
        },
    ) else {
        panic!("recursive multi-actor source must resolve");
    };
    assert_eq!(seeds.len(), 64);
    for (idx, seed) in seeds.iter().enumerate() {
        assert_eq!(seed.node, 100 + idx);
        assert_eq!(seed.path, direct_path);
    }

    let SinkResolution::Resolved(probes) = resolve_sink_endpoint(
        &places,
        &table,
        &SinkEndpoint::CapabilityArgument {
            cap_id: 7,
            path: mutual_path.clone(),
        },
    ) else {
        panic!("recursive multi-actor sink must resolve");
    };
    assert_eq!(probes.len(), 64);
    for (idx, probe) in probes.iter().enumerate() {
        assert_eq!(probe.node, 200 + idx);
        assert_eq!(probe.path, mutual_path);
    }
}
