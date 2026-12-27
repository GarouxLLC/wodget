use actor_broker_checked::host_ops::{
    admit_app_pref, admit_host_op, encode_pref_key, AppPrefGrant, HostOpGrant, HostOpPolicy,
    MAX_PREF_KEY_BYTES,
};
use actor_broker_checked::lifecycle::LifecycleMachine;
use actor_broker_checked::relay::{
    check_app_pref_grants_covered, check_invalidation_grants_covered, check_relay_table_covered,
    check_store_grants_covered, CheckedRelayRouter, InvalidationEdge, RelayEdge, RelayRouter,
    StoreReadGrant, StoreWriteGrant, RELAY_KIND_APP_PREF, RELAY_KIND_INVALIDATION,
    RELAY_KIND_STORE,
};
use actor_broker_checked::surfaces::{
    admit_dom_op, encode_scope_local_id, validate_slot_table, DomOpKind, NodeOwnership, SlotEntry,
    MAX_SLOTS,
};

#[test]
fn ai02_host_op_dual_approval_and_liveness() {
    let grant = HostOpGrant {
        actor_id: 1,
        op_kind: 2,
        target_id: 42,
    };
    let other = HostOpGrant {
        actor_id: 1,
        op_kind: 2,
        target_id: 99,
    };
    let policy = HostOpPolicy {
        declared: vec![other, grant],
        approved: vec![grant],
    };

    assert!(admit_host_op(&policy, true, &grant, 1, 0));
    assert!(!admit_host_op(&policy, false, &grant, 1, 0));
    assert!(!admit_host_op(&policy, true, &grant, 0, 0));
    assert!(!admit_host_op(&policy, true, &other, 0, 0));
    assert!(!admit_host_op(&policy, true, &grant, 2, 0));
    assert!(!admit_host_op(&policy, true, &grant, 1, 1));
}

#[test]
fn ai02_pref_key_encoding_injective_and_bounded() {
    let k_a = b"theme".to_vec();
    let k_b = b"theme".to_vec();
    let enc_0 = encode_pref_key(0, &k_a).unwrap();
    let enc_1 = encode_pref_key(1, &k_b).unwrap();
    assert_ne!(enc_0, enc_1);
    assert_eq!(enc_0.len(), 8 + k_a.len());
    assert_eq!(&enc_0[..8], &0u64.to_le_bytes());
    assert_eq!(&enc_1[..8], &1u64.to_le_bytes());

    let max_key = vec![b'x'; MAX_PREF_KEY_BYTES];
    assert_eq!(
        encode_pref_key(7, &max_key).unwrap().len(),
        8 + MAX_PREF_KEY_BYTES
    );

    let oversized = vec![b'x'; MAX_PREF_KEY_BYTES + 1];
    assert!(encode_pref_key(7, &oversized).is_none());
}

#[test]
fn ai02_app_pref_dual_approval_and_liveness() {
    let read_grant = AppPrefGrant {
        actor_id: 2,
        key_id: 10,
        write: false,
    };
    let write_grant = AppPrefGrant {
        actor_id: 2,
        key_id: 10,
        write: true,
    };
    let declared = vec![read_grant, write_grant];
    let approved = vec![read_grant];

    assert!(admit_app_pref(
        &declared,
        &approved,
        true,
        &read_grant,
        0,
        0
    ));
    assert!(!admit_app_pref(
        &declared,
        &approved,
        false,
        &read_grant,
        0,
        0
    ));
    assert!(!admit_app_pref(
        &declared,
        &approved,
        true,
        &write_grant,
        1,
        0
    ));
}

#[test]
fn ai03_slot_table_validation_and_nesting_rejection() {
    let valid_slots = vec![
        SlotEntry {
            slot_id: 10,
            actor_idx: 0,
            parent_slot: None,
        },
        SlotEntry {
            slot_id: 20,
            actor_idx: 1,
            parent_slot: Some(999), // host container outside actor slots
        },
    ];
    let ok_pairs = vec![(999, 10)];
    assert!(validate_slot_table(2, &valid_slots, &ok_pairs));

    // Reject actor_count == 0
    assert!(!validate_slot_table(0, &vec![], &vec![]));

    // Reject actor_idx out of bounds
    assert!(!validate_slot_table(1, &valid_slots, &vec![]));

    // Reject duplicate slot_id
    let dup_slots = vec![
        SlotEntry {
            slot_id: 10,
            actor_idx: 0,
            parent_slot: None,
        },
        SlotEntry {
            slot_id: 10,
            actor_idx: 1,
            parent_slot: None,
        },
    ];
    assert!(!validate_slot_table(2, &dup_slots, &vec![]));

    // Reject cross-actor parent_slot nesting
    let nested_parent = vec![
        SlotEntry {
            slot_id: 10,
            actor_idx: 0,
            parent_slot: None,
        },
        SlotEntry {
            slot_id: 20,
            actor_idx: 1,
            parent_slot: Some(10),
        },
    ];
    assert!(!validate_slot_table(2, &nested_parent, &vec![]));

    // Reject cross-slot nesting pair
    let bad_pairs = vec![(10, 20)];
    assert!(!validate_slot_table(2, &valid_slots, &bad_pairs));

    // Reject exceeding MAX_SLOTS
    let too_many: Vec<SlotEntry> = (0..=MAX_SLOTS)
        .map(|i| SlotEntry {
            slot_id: i,
            actor_idx: 0,
            parent_slot: None,
        })
        .collect();
    assert!(!validate_slot_table(1, &too_many, &vec![]));
}

#[test]
fn ai03_dom_op_ownership_and_scope_local_id() {
    let slots = vec![
        SlotEntry {
            slot_id: 100,
            actor_idx: 0,
            parent_slot: None,
        },
        SlotEntry {
            slot_id: 200,
            actor_idx: 1,
            parent_slot: None,
        },
    ];
    let nodes = vec![
        NodeOwnership {
            node_id: 1,
            slot_id: 100,
            actor_idx: 0,
        },
        NodeOwnership {
            node_id: 2,
            slot_id: 200,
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
        assert!(admit_dom_op(&slots, &nodes, 0, true, op, 1, 0, 0));
        // Reject dead actor
        assert!(!admit_dom_op(&slots, &nodes, 0, false, op, 1, 0, 0));
        // Reject mismatched target_node_id
        assert!(!admit_dom_op(&slots, &nodes, 0, true, op, 999, 0, 0));
        assert!(!admit_dom_op(&slots, &nodes, 0, true, op, 2, 0, 0));
        // Reject foreign acting_actor / foreign node / foreign slot
        assert!(!admit_dom_op(&slots, &nodes, 1, true, op, 1, 0, 0));
        assert!(!admit_dom_op(&slots, &nodes, 0, true, op, 2, 1, 1));
        assert!(!admit_dom_op(&slots, &nodes, 0, true, op, 1, 0, 1));
    }

    let id1 = encode_scope_local_id(1, 2, 3).unwrap();
    let id2 = encode_scope_local_id(1, 2, 4).unwrap();
    let id3 = encode_scope_local_id(1, 3, 3).unwrap();
    assert_eq!(id1.len(), 12);
    assert_ne!(id1, id2);
    assert_ne!(id1, id3);
    assert!(encode_scope_local_id(u32::MAX as usize, 0, 0).is_some());
    #[cfg(target_pointer_width = "64")]
    assert!(encode_scope_local_id((u32::MAX as usize) + 1, 0, 0).is_none());
}

#[test]
fn ai04_lifecycle_isolation_cancel_and_generation() {
    let mut m = LifecycleMachine::new(2);
    assert_eq!(m.actor_len(), 2);
    assert!(m.is_actor_alive(0));
    assert!(m.is_actor_alive(1));

    let s0_a = m.register_scope(0, 10).unwrap();
    let s0_b = m.register_scope(0, 11).unwrap();
    let s1_a = m.register_scope(1, 20).unwrap();

    // Cannot spawn with foreign scope
    assert!(m.spawn_invocation(0, s1_a).is_none());

    let inv0 = m.spawn_invocation(0, s0_a).unwrap();
    let inv1 = m.spawn_invocation(0, s0_b).unwrap();
    let inv2 = m.spawn_invocation(1, s1_a).unwrap();

    assert!(m.deliver(inv0));
    assert!(m.deliver(inv1));
    assert!(m.deliver(inv2));

    // One-shot cancel accounting
    assert!(m.cancel(inv0));
    assert_eq!(m.cancel_count(), 1);
    assert!(!m.cancel(inv0));
    assert_eq!(m.cancel_count(), 1);
    assert!(!m.deliver(inv0));
    assert!(m.is_invocation_cancelled(inv0));
    assert!(!m.is_invocation_live(inv0));

    // Retiring s0_b leaves actor 1 and s0_a untouched
    assert!(m.retire_scope(0, s0_b));
    assert!(!m.is_scope_alive(s0_b));
    assert!(!m.deliver(inv1));
    assert!(m.is_scope_alive(s0_a));
    assert!(m.deliver(inv2));

    // Generation bump invalidates prior invocations on actor 1
    assert!(m.advance_generation(1));
    assert_eq!(m.actor_generation(1), Some(1));
    assert!(!m.deliver(inv2));
    let inv3 = m.spawn_invocation(1, s1_a).unwrap();
    assert!(m.deliver(inv3));

    // Retiring actor 0 leaves actor 1 completely unaffected
    assert!(m.retire_actor(0));
    assert!(!m.is_actor_alive(0));
    assert!(!m.retire_actor(0));
    assert!(m.register_scope(0, 99).is_none());
    assert!(!m.advance_generation(0));

    assert!(m.is_actor_alive(1));
    assert!(m.is_scope_alive(s1_a));
    assert!(m.deliver(inv3));
}

#[test]
fn ai05_and_ai06_relay_routing_and_flow_graph_bridge() {
    let mut router = RelayRouter::new(2);
    let live = vec![true, false, true, true];

    let write = StoreWriteGrant {
        writer_actor: 0,
        cap_id: 5,
        store_id: 100,
        field_id: 1,
    };
    let declared_writes = vec![write];
    let approved_writes = vec![write];
    let approved_reads = vec![
        StoreReadGrant {
            reader_actor: 3,
            store_id: 100,
        },
        StoreReadGrant {
            reader_actor: 1,
            store_id: 100,
        }, // dead actor
        StoreReadGrant {
            reader_actor: 2,
            store_id: 100,
        },
        StoreReadGrant {
            reader_actor: 0,
            store_id: 200,
        }, // different store
    ];

    let (seq1, recipients) = router
        .route_store_write(
            4,
            &live,
            &declared_writes,
            &approved_writes,
            &approved_reads,
            &write,
            0,
            0,
        )
        .unwrap();
    assert_eq!(seq1, 1);
    assert_eq!(recipients, vec![2, 3]);

    let edge_ok = InvalidationEdge {
        writer_actor: 0,
        op_id: 7,
        when_tag: 1,
        reader_actor: 2,
        query_id: 55,
        late_allowed: true,
    };
    let edge_not_late = InvalidationEdge {
        writer_actor: 0,
        op_id: 7,
        when_tag: 1,
        reader_actor: 3,
        query_id: 66,
        late_allowed: false,
    };
    let edge_unapproved = InvalidationEdge {
        writer_actor: 0,
        op_id: 7,
        when_tag: 1,
        reader_actor: 0,
        query_id: 77,
        late_allowed: true,
    };
    let declared_edges = vec![edge_ok, edge_not_late, edge_unapproved];
    let approved_edges = vec![edge_ok, edge_not_late];

    let (seq2, targets) = router
        .route_invalidation(4, &live, &declared_edges, &approved_edges, 0, 7, 1, true)
        .unwrap();
    assert_eq!(seq2, 2);
    assert_eq!(targets, vec![(2, 55)]);

    // Pass budget exhausted -> fail closed
    assert!(router
        .route_store_write(
            4,
            &live,
            &declared_writes,
            &approved_writes,
            &approved_reads,
            &write,
            0,
            0,
        )
        .is_none());

    // Reset per-drain passes preserves lifetime relay_seq and allows routing again.
    router.reset_drain_passes();
    assert_eq!(router.relay_passes(), 0);
    assert_eq!(router.relay_seq(), 2);
    assert_eq!(router.max_relay_passes(), 2);
    let (seq3, recipients3) = router
        .route_store_write(
            4,
            &live,
            &declared_writes,
            &approved_writes,
            &approved_reads,
            &write,
            0,
            0,
        )
        .unwrap();
    assert_eq!(seq3, 3);
    assert_eq!(recipients3, vec![2, 3]);

    // AI-06 relay table coverage check
    let e_store = RelayEdge {
        kind: RELAY_KIND_STORE,
        writer_actor: 0,
        reader_actor: 2,
        channel_id: 100,
        sub_id: 1,
    };
    let e_inv = RelayEdge {
        kind: RELAY_KIND_INVALIDATION,
        writer_actor: 0,
        reader_actor: 2,
        channel_id: 7,
        sub_id: 55,
    };
    let e_pref = RelayEdge {
        kind: RELAY_KIND_APP_PREF,
        writer_actor: 0,
        reader_actor: 3,
        channel_id: 10,
        sub_id: 0,
    };
    let broker_relays = vec![e_store, e_inv];
    let fg_covering = vec![e_pref, e_inv, e_store];
    let fg_missing = vec![e_store, e_pref];

    assert!(check_relay_table_covered(&broker_relays, &fg_covering));
    assert!(!check_relay_table_covered(&broker_relays, &fg_missing));
}

#[test]
fn ai06_checked_relay_router_rejects_uncovered_grant_tables_and_routes_covered() {
    let live = vec![true, false, true, true];

    let write = StoreWriteGrant {
        writer_actor: 0,
        cap_id: 5,
        store_id: 100,
        field_id: 1,
    };
    let unapproved_write = StoreWriteGrant {
        writer_actor: 2,
        cap_id: 9,
        store_id: 100,
        field_id: 2,
    };
    let declared_writes = vec![write, unapproved_write];
    let approved_writes = vec![write];
    let approved_reads = vec![
        StoreReadGrant {
            reader_actor: 3,
            store_id: 100,
        },
        StoreReadGrant {
            reader_actor: 1,
            store_id: 100,
        }, // dead actor still covered in grant table
        StoreReadGrant {
            reader_actor: 2,
            store_id: 100,
        },
        StoreReadGrant {
            reader_actor: 0,
            store_id: 200,
        }, // different store
    ];

    let inv_ok = InvalidationEdge {
        writer_actor: 0,
        op_id: 7,
        when_tag: 1,
        reader_actor: 2,
        query_id: 55,
        late_allowed: true,
    };
    let inv_not_late = InvalidationEdge {
        writer_actor: 0,
        op_id: 7,
        when_tag: 1,
        reader_actor: 3,
        query_id: 66,
        late_allowed: false,
    };
    let inv_unapproved = InvalidationEdge {
        writer_actor: 0,
        op_id: 7,
        when_tag: 1,
        reader_actor: 0,
        query_id: 77,
        late_allowed: true,
    };
    let declared_invs = vec![inv_ok, inv_not_late, inv_unapproved];
    let approved_invs = vec![inv_ok, inv_not_late];

    // Reviewer counterexample: empty flow_graph_relays with non-empty store/invalidation
    // grant tables MUST be rejected at CheckedRelayRouter construction!
    let empty_fg: Vec<RelayEdge> = vec![];
    assert!(!check_store_grants_covered(
        &declared_writes,
        &approved_writes,
        &approved_reads,
        &empty_fg,
    ));
    assert!(!check_invalidation_grants_covered(
        &declared_invs,
        &approved_invs,
        &empty_fg,
    ));
    assert!(CheckedRelayRouter::new(
        4,
        declared_writes.clone(),
        approved_writes.clone(),
        approved_reads.clone(),
        declared_invs.clone(),
        approved_invs.clone(),
        &empty_fg,
    )
    .is_none());

    let store_edges = vec![
        RelayEdge {
            kind: RELAY_KIND_STORE,
            writer_actor: 0,
            reader_actor: 1,
            channel_id: 100,
            sub_id: 1,
        },
        RelayEdge {
            kind: RELAY_KIND_STORE,
            writer_actor: 0,
            reader_actor: 2,
            channel_id: 100,
            sub_id: 1,
        },
        RelayEdge {
            kind: RELAY_KIND_STORE,
            writer_actor: 0,
            reader_actor: 3,
            channel_id: 100,
            sub_id: 1,
        },
    ];
    let inv_edges = vec![
        RelayEdge {
            kind: RELAY_KIND_INVALIDATION,
            writer_actor: 0,
            reader_actor: 2,
            channel_id: 7,
            sub_id: 55,
        },
        RelayEdge {
            kind: RELAY_KIND_INVALIDATION,
            writer_actor: 0,
            reader_actor: 3,
            channel_id: 7,
            sub_id: 66,
        },
    ];

    // Only store edges covered -> still rejected due to missing invalidation edges.
    assert!(check_store_grants_covered(
        &declared_writes,
        &approved_writes,
        &approved_reads,
        &store_edges,
    ));
    assert!(!check_invalidation_grants_covered(
        &declared_invs,
        &approved_invs,
        &store_edges,
    ));
    assert!(CheckedRelayRouter::new(
        4,
        declared_writes.clone(),
        approved_writes.clone(),
        approved_reads.clone(),
        declared_invs.clone(),
        approved_invs.clone(),
        &store_edges,
    )
    .is_none());

    // Only invalidation edges covered -> rejected due to missing store edges.
    assert!(CheckedRelayRouter::new(
        4,
        declared_writes.clone(),
        approved_writes.clone(),
        approved_reads.clone(),
        declared_invs.clone(),
        approved_invs.clone(),
        &inv_edges,
    )
    .is_none());

    // Complete flow_graph_relays -> CheckedRelayRouter succeeds and routes all covered targets!
    let mut full_fg = store_edges.clone();
    full_fg.extend(inv_edges.clone());

    let mut checked = CheckedRelayRouter::new(
        2,
        declared_writes,
        approved_writes,
        approved_reads,
        declared_invs,
        approved_invs,
        &full_fg,
    )
    .expect("complete flow_graph_relays must admit CheckedRelayRouter");

    let (seq1, recipients) = checked.route_store_write(4, &live, &write, 0, 0).unwrap();
    assert_eq!(seq1, 1);
    assert_eq!(recipients, vec![2, 3]);
    for &r in &recipients {
        assert!(full_fg.contains(&RelayEdge {
            kind: RELAY_KIND_STORE,
            writer_actor: write.writer_actor,
            reader_actor: r,
            channel_id: write.store_id,
            sub_id: write.field_id,
        }));
    }

    // Unapproved write is still rejected.
    assert!(checked
        .route_store_write(4, &live, &unapproved_write, 1, 0)
        .is_none());

    let (seq2, targets) = checked.route_invalidation(4, &live, 0, 7, 1, true).unwrap();
    assert_eq!(seq2, 2);
    assert_eq!(targets, vec![(2, 55)]);
    for &(r, q) in &targets {
        assert!(full_fg.contains(&RelayEdge {
            kind: RELAY_KIND_INVALIDATION,
            writer_actor: 0,
            reader_actor: r,
            channel_id: 7,
            sub_id: q,
        }));
    }

    assert_eq!(checked.relay_seq(), 2);
    assert_eq!(checked.relay_passes(), 2);
    assert_eq!(checked.max_relay_passes(), 2);

    // Budget exhausted -> fail closed.
    assert!(checked.route_store_write(4, &live, &write, 0, 0).is_none());
    assert!(checked
        .route_invalidation(4, &live, 0, 7, 1, false)
        .is_none());

    // Resetting per-drain passes restores the per-drain budget without resetting
    // the lifetime monotonic `relay_seq` counter or altering routing tables.
    checked.reset_drain_passes();
    assert_eq!(checked.relay_passes(), 0);
    assert_eq!(checked.relay_seq(), 2);
    assert_eq!(checked.max_relay_passes(), 2);
    let (seq3, recipients3) = checked.route_store_write(4, &live, &write, 0, 0).unwrap();
    assert_eq!(seq3, 3);
    assert_eq!(recipients3, vec![2, 3]);
    assert_eq!(checked.relay_passes(), 1);
    assert_eq!(checked.relay_seq(), 3);

    // App-pref grant coverage check (dual-approved writer + dual-approved grants sharing key_id).
    let pref_writer = AppPrefGrant {
        actor_id: 0,
        key_id: 10,
        write: true,
    };
    let pref_reader = AppPrefGrant {
        actor_id: 3,
        key_id: 10,
        write: false,
    };
    let pref_other_key = AppPrefGrant {
        actor_id: 2,
        key_id: 99,
        write: false,
    };
    let pref_unapproved = AppPrefGrant {
        actor_id: 1,
        key_id: 10,
        write: false,
    };
    let declared_prefs = vec![pref_writer, pref_reader, pref_other_key, pref_unapproved];
    let approved_prefs = vec![pref_writer, pref_reader, pref_other_key];

    let fg_pref_complete = vec![
        RelayEdge {
            kind: RELAY_KIND_APP_PREF,
            writer_actor: 0,
            reader_actor: 0,
            channel_id: 10,
            sub_id: 0,
        },
        RelayEdge {
            kind: RELAY_KIND_APP_PREF,
            writer_actor: 0,
            reader_actor: 3,
            channel_id: 10,
            sub_id: 0,
        },
    ];
    let fg_pref_missing = vec![RelayEdge {
        kind: RELAY_KIND_APP_PREF,
        writer_actor: 0,
        reader_actor: 0,
        channel_id: 10,
        sub_id: 0,
    }];

    assert!(check_app_pref_grants_covered(
        &declared_prefs,
        &approved_prefs,
        &fg_pref_complete,
    ));
    assert!(!check_app_pref_grants_covered(
        &declared_prefs,
        &approved_prefs,
        &fg_pref_missing,
    ));
    assert!(!check_app_pref_grants_covered(
        &declared_prefs,
        &approved_prefs,
        &empty_fg,
    ));
}
