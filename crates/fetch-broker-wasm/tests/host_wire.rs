//! Independent fixture bytes for the candidate host protocol.
use fetch_broker_wasm::{
    Broker,
    host_wire::{ERR_PROTOCOL, MAX_REQUEST_BYTES},
};

fn envelope(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = b"WHST\x01\x00".to_vec();
    v.extend([tag, 0]);
    v.extend((body.len() as u32).to_le_bytes());
    v.extend(body);
    v
}
fn counted(data: &[u8]) -> Vec<u8> {
    let mut bytes = (data.len() as u32).to_le_bytes().to_vec();
    bytes.extend(data);
    bytes
}

fn push_name(dst: &mut Vec<u8>, name: &str, id: u32) {
    dst.extend(1u32.to_le_bytes());
    dst.extend(counted(name.as_bytes()));
    dst.extend(id.to_le_bytes());
}

fn relay_session() -> (Broker, Vec<u8>) {
    use actor_broker_checked::relay::{
        RELAY_KIND_STORE, RelayEdge, StoreReadGrant, StoreWriteGrant,
    };
    use fetch_broker_wasm::{
        dom_broker::{DomSlotDecl, InitDomSlotsInput, encode_init_dom_slots},
        unified::{InitRelaysInput, encode_init_relays},
    };
    let mut b = Broker::new();
    let grant = StoreWriteGrant {
        writer_actor: 1,
        cap_id: 1,
        store_id: 10,
        field_id: 0,
    };
    let input = InitRelaysInput {
        actor_count: 2,
        max_relay_passes: 4,
        declared_writes: vec![grant],
        approved_writes: vec![grant],
        approved_reads: vec![StoreReadGrant {
            reader_actor: 0,
            store_id: 10,
        }],
        declared_invalidations: vec![],
        approved_invalidations: vec![],
        flow_graph_relays: vec![RelayEdge {
            kind: RELAY_KIND_STORE,
            writer_actor: 1,
            reader_actor: 0,
            channel_id: 10,
            sub_id: 0,
        }],
    };
    assert_eq!(b.init_relays_bytes(&encode_init_relays(&input)), 1);
    let mut names = Vec::new();
    push_name(&mut names, "set", 1);
    push_name(&mut names, "store", 10);
    names.extend(1u32.to_le_bytes());
    names.extend(counted(b"store"));
    push_name(&mut names, "field", 0);
    names.extend([0; 4]);
    push_name(&mut names, "", 0);
    names.extend([0; 4]);
    let slots = encode_init_dom_slots(&InitDomSlotsInput {
        actor_count: 2,
        slots: (0..2)
            .map(|actor_idx| DomSlotDecl {
                actor_idx,
                slot_id: actor_idx + 1,
                parent_slot: None,
                slot_name: format!("a{actor_idx}"),
            })
            .collect(),
        nested_pairs: vec![],
    });
    let mut body = 1u64.to_le_bytes().to_vec();
    body.push(3);
    body.extend(counted(&names));
    body.extend(counted(&slots));
    assert_eq!(b.host_step_bytes(&envelope(1, &body)), 1);
    let writer = b.output()[36..56].to_vec();
    (b, writer)
}

fn commit_intents(b: &mut Broker, owner: &[u8], turn: u64, intents: &[Vec<u8>]) -> u64 {
    let mut body = owner.to_vec();
    body.extend(turn.to_le_bytes());
    body.extend([0; 2]);
    let mut frame = b"MRFW".to_vec();
    frame.extend([0; 4]);
    frame.extend((intents.len() as u32).to_le_bytes());
    frame.extend(intents.concat());
    frame.extend([0; 28]);
    body.extend(counted(&frame));
    assert_eq!(b.host_step_bytes(&envelope(2, &body)), 1);
    assert_eq!(b.output()[6], 102);
    let mut finish = b.output()[12..48].to_vec();
    finish.extend([0; 5]);
    assert_eq!(b.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(b.output()[6], 104);
    assert_eq!(&b.output()[56..], &[0; 4]);
    u64::from_le_bytes(b.output()[48..56].try_into().unwrap())
}

fn write(tx: u32, value: &str) -> Vec<u8> {
    let mut bytes = vec![if tx == 0 { 4 } else { 6 }, 1, 0, 0, 0];
    if tx != 0 {
        bytes.extend(tx.to_le_bytes());
    }
    for name in ["set", "store", "field", value] {
        bytes.extend(counted(name.as_bytes()));
    }
    bytes
}

fn next_relay(cursor: u64) -> Vec<u8> {
    let mut bytes = vec![6];
    bytes.extend(cursor.to_le_bytes());
    envelope(4, &bytes)
}

fn relay_ack(writer: &[u8], cursor: u64, outcome: u8) -> Vec<u8> {
    let mut reader = writer.to_vec();
    reader[8] = 0;
    let mut result = vec![18, 4];
    result.extend(reader);
    result.extend(cursor.to_le_bytes());
    result.push(outcome);
    envelope(4, &result)
}

#[test]
fn relay_reply_is_bound_to_one_recipient_entry_and_cursor() {
    let (mut b, writer) = relay_session();
    let cursor = commit_intents(&mut b, &writer, 1, &[write(0, "1")]);
    assert_eq!(b.host_step_bytes(&next_relay(cursor)), 1);
    let serial = u64::from_le_bytes(b.output()[28..36].try_into().unwrap());
    assert_eq!(b.host_step_bytes(&next_relay(serial)), ERR_PROTOCOL);
    let mut frame = b"MRFW".to_vec();
    frame.extend([0; 36]);
    let mut input = writer.clone();
    input[8] = 0;
    input.extend(1u64.to_le_bytes());
    input.extend([4, 0]);
    input.extend(serial.to_le_bytes());
    input.extend(counted(&frame));
    for offset in [8, 12, 20, 28, 30] {
        let mut wrong = input.clone();
        wrong[offset] ^= 1;
        assert_eq!(b.host_step_bytes(&envelope(2, &wrong)), 1);
        assert_eq!(b.output(), envelope(106, &[]), "offset {offset}");
    }
    assert_eq!(b.host_step_bytes(&envelope(2, &input)), 1);
    assert_eq!(b.output()[6], 102);
    let mut finish = b.output()[12..48].to_vec();
    finish.extend([0; 5]);
    assert_eq!(b.host_step_bytes(&next_relay(serial)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(b.output()[6], 104);
    assert_eq!(b.host_step_bytes(&envelope(2, &input)), 1);
    assert_eq!(b.output(), envelope(106, &[]));
    assert_eq!(b.host_step_bytes(&next_relay(serial)), 1);
    assert_eq!(&b.output()[28..], &[0; 8]);
}

#[test]
fn relay_failure_retires_reader_once_and_releases_drain() {
    for outcome in [1, 2] {
        let (mut b, writer) = relay_session();
        let cursor = commit_intents(&mut b, &writer, 1, &[write(0, "1")]);
        assert_eq!(b.host_step_bytes(&next_relay(cursor)), 1);
        let serial = u64::from_le_bytes(b.output()[28..36].try_into().unwrap());
        let result = relay_ack(&writer, serial, outcome);
        assert_eq!(b.host_step_bytes(&result), 1);
        assert_eq!(b.output()[6], 105);
        assert_eq!(b.host_step_bytes(&result), 1);
        assert_eq!(b.output(), envelope(106, &[]));
        assert_eq!(b.host_step_bytes(&next_relay(serial)), 1);
        assert_eq!(&b.output()[28..], &[0; 8]);
    }
}

#[test]
fn recursive_relay_keeps_atomic_batches_and_cancels_deferred_timer() {
    for tx in [0, 7] {
        let (mut b, writer) = relay_session();
        let timer = vec![3, 42, 0, 0, 0, 5, 0, 0, 0];
        let cursor = commit_intents(&mut b, &writer, 1, &[write(tx, "1"), timer, write(tx, "2")]);
        assert_ne!(cursor, 0);
        assert_eq!(b.host_step_bytes(&next_relay(cursor + 1)), ERR_PROTOCOL);
        assert_eq!(b.host_step_bytes(&next_relay(cursor)), 1);
        // Two writes arrive together, including the intermediate value, in frame order.
        let mut expected = vec![1, 0, 0, 0, 0, 2, 0, 0, 0];
        for seq in 1u32..=2 {
            expected.extend(counted(b"store"));
            expected.extend(counted(b"field"));
            expected.extend(seq.to_le_bytes());
            expected.extend(counted(seq.to_string().as_bytes()));
        }
        assert_eq!(&b.output()[36..], expected);
        let cursor = u64::from_le_bytes(b.output()[28..36].try_into().unwrap());
        assert_eq!(b.host_step_bytes(&relay_ack(&writer, cursor, 0)), 1);
        assert_eq!(b.output(), envelope(104, &[]));
        let cancel = vec![2, 42, 0, 0, 0];
        assert_eq!(
            commit_intents(&mut b, &writer, 2, &[cancel, write(tx, "3")]),
            0
        );
        assert_eq!(b.host_step_bytes(&next_relay(cursor)), 1);
        assert_eq!(b.output()[36], 1);
        let cursor = u64::from_le_bytes(b.output()[28..36].try_into().unwrap());
        assert_eq!(b.host_step_bytes(&relay_ack(&writer, cursor, 0)), 1);
        assert_eq!(b.output(), envelope(104, &[]));
        assert_eq!(b.host_step_bytes(&next_relay(cursor)), 1);
        assert_eq!(b.output()[36], 5);
        assert_eq!(
            &b.output()[49..],
            &[1, 0, 0, 0, 2, 0, 4, 0, 0, 0, 1, 0, 0, 0]
        );
        let cursor = u64::from_le_bytes(b.output()[28..36].try_into().unwrap());
        assert_eq!(b.host_step_bytes(&next_relay(cursor)), 1);
        assert_eq!(&b.output()[28..], &[0; 8]);
        assert_eq!(b.host_step_bytes(&next_relay(cursor)), ERR_PROTOCOL);
        assert_eq!(b.host_step_bytes(&envelope(4, &[2])), 1);
        assert_eq!(b.output(), envelope(104, &[0; 4]));
    }
}

fn slots() -> Vec<u8> {
    // Single actor, default slot 1 named a0, no parent or nested pairs.
    vec![
        1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 97, 48, 0, 0, 0, 0,
    ]
}

fn bind() -> Vec<u8> {
    let mut body = vec![1, 0, 0, 0, 0, 0, 0, 0, 1];
    body.extend(counted(&slots()));
    envelope(1, &body)
}

fn bound() -> Broker {
    let mut b = Broker::new();
    assert_eq!(b.host_step_bytes(&bind()), 1);
    assert_eq!(
        &b.output()[..16],
        b"WHST\x01\x00e\x00\x20\x00\x00\x00\x01\x00\x00\x00"
    );
    b
}

fn prepare(effect: &[u8]) -> Vec<u8> {
    let mut body = vec![
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut frame = vec![
        77, 82, 70, 87, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 65, 1, 0, 0, 0,
    ];
    frame.extend(effect);
    frame.extend([0; 28]);
    body.extend(counted(&frame));
    envelope(2, &body)
}

#[test]
fn timer_disclosed_only_on_matching_finish() {
    let mut b = bound();
    assert_eq!(
        b.host_step_bytes(&prepare(&[3, 42, 0, 0, 0, 10, 0, 0, 0])),
        1
    );
    assert_eq!(b.output()[6], 102);
    assert_eq!(
        &b.output()[48..],
        &[
            1, 0, 0, 0, 0, 0, 17, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 65
        ]
    );
    let mut finish = b.output()[12..48].to_vec();
    finish.extend([1, 0, 0, 0, 0]);
    assert_eq!(b.dom_state().unwrap().node_count(), 0);
    let mut stale = finish.clone();
    stale[28] = 99;
    assert_eq!(b.host_step_bytes(&envelope(3, &stale)), 1);
    assert_eq!(b.output(), envelope(106, &[]));
    assert_eq!(b.dom_state().unwrap().node_count(), 0);
    assert_eq!(b.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(b.dom_state().unwrap().node_count(), 1);
    assert_eq!(b.output()[6], 104);
    assert_eq!(
        &b.output()[44..],
        &[1, 0, 0, 0, 3, 0, 8, 0, 0, 0, 42, 0, 0, 0, 10, 0, 0, 0]
    );
    assert_eq!(b.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(b.output(), envelope(106, &[]));
}

#[test]
fn reject_mixed_protocols_and_bad_inputs_without_stale_output() {
    let mut b = bound();
    assert_eq!(b.reset(), ERR_PROTOCOL);
    assert_eq!(b.init_bytes(&[]), ERR_PROTOCOL);
    assert_eq!(b.init_dom_slots_bytes(&slots()), ERR_PROTOCOL);
    assert_eq!(b.init_host_grants_bytes(&[]), ERR_PROTOCOL);
    assert_eq!(b.init_relays_bytes(&[]), ERR_PROTOCOL);
    assert!(b.output().is_empty());
    assert_eq!(b.host_step_bytes(&bind()), ERR_PROTOCOL);
    let valid = prepare(&[3, 42, 0, 0, 0, 10, 0, 0, 0]);
    for n in 0..valid.len() {
        assert!(b.host_step_bytes(&valid[..n]) < 0);
        assert!(b.output().is_empty());
    }
    let mut bad_version = valid.clone();
    bad_version[4] = 2;
    assert_eq!(b.host_step_bytes(&bad_version), ERR_PROTOCOL);
    let mut trailing = valid.clone();
    trailing.push(0);
    trailing[8] += 1;
    assert!(b.host_step_bytes(&trailing) < 0);
    assert!(b.reserve_host_input(MAX_REQUEST_BYTES + 1).is_none());
    assert!(b.reserve_host_input(MAX_REQUEST_BYTES).is_some());
    assert_eq!(b.host_step_bytes(&valid), 1);
    assert_eq!(b.output()[6], 102);
    let mut old = Broker::new();
    assert_eq!(old.init_dom_slots_bytes(&slots()), 1);
    assert_eq!(old.host_step_bytes(&bind()), ERR_PROTOCOL);
}

#[test]
fn live_csr_empty_frame_and_rejected_rebind() {
    let mut request = bind();
    request[20] = 2;
    let mut broker = Broker::new();
    assert_eq!(broker.host_step_bytes(&request), 1);
    assert_eq!(broker.host_step_bytes(&bind()), ERR_PROTOCOL);
    let mut body = prepare(&[])[12..42].to_vec();
    let mut empty = b"MRFW".to_vec();
    empty.extend([0; 36]);
    body.extend(counted(&empty));
    assert_eq!(broker.host_step_bytes(&envelope(2, &body)), 1);
    assert_eq!(broker.output()[6], 102);
    assert_eq!(&broker.output()[48..], &[0; 4]);
    let mut finish = broker.output()[12..48].to_vec();
    finish.extend([0; 5]);
    assert_eq!(broker.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(broker.output(), envelope(104, &[0; 40]));
    assert_eq!(broker.host_step_bytes(&envelope(2, &body)), 1);
    assert_eq!(broker.output(), envelope(106, &[]));
}

#[test]
fn live_timers_use_opaque_handles_and_claim_exactly_once() {
    let mut request = bind();
    request[20] = 2;
    let mut broker = Broker::new();
    assert_eq!(broker.host_step_bytes(&request), 1);
    let owner = broker.output()[16..36].to_vec();
    let fire = envelope(4, &[1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    let counts = envelope(4, &[2]);
    assert_eq!(
        broker.host_step_bytes(&prepare(&[3, 42, 0, 0, 0, 10, 0, 0, 0])),
        1
    );
    let mut finish = broker.output()[12..48].to_vec();
    finish.extend([1, 0, 0, 0, 0]);
    assert_eq!(broker.host_step_bytes(&fire), ERR_PROTOCOL);
    assert_eq!(broker.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(
        &broker.output()[48..],
        &[1, 0, 0, 0, 3, 0, 8, 0, 0, 0, 1, 0, 0, 0, 10, 0, 0, 0]
    );
    assert_eq!(broker.host_step_bytes(&counts), 1);
    assert_eq!(broker.output(), envelope(104, &[1, 0, 0, 0]));
    let mut gap = fire.clone();
    gap[17] = 2;
    assert_eq!(broker.host_step_bytes(&gap), ERR_PROTOCOL);
    gap[17] = 0;
    assert_eq!(broker.host_step_bytes(&gap), 1);
    assert_eq!(broker.output(), envelope(106, &[]));
    let mut trailing = fire.clone();
    trailing.push(0);
    trailing[8] += 1;
    assert!(broker.host_step_bytes(&trailing) < 0);
    assert_eq!(broker.host_step_bytes(&fire), 1);
    assert_eq!(&broker.output()[12..32], owner);
    assert_eq!(
        &broker.output()[32..],
        &[42, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(broker.host_step_bytes(&fire), 1);
    assert_eq!(broker.output(), envelope(106, &[]));
    assert_eq!(broker.host_step_bytes(&counts), 1);
    assert_eq!(broker.output(), envelope(104, &[0; 4]));

    // No unkeyed event, relay reply or other ordinal can consume this grant.
    let mut body = owner.clone();
    body.extend(2u64.to_le_bytes());
    body.extend([6, 0]);
    body.extend(1u64.to_le_bytes());
    let mut empty = b"MRFW".to_vec();
    empty.extend([0; 36]);
    body.extend(counted(&empty));
    for (at, value) in [(0, 2), (8, 1), (12, 2), (20, 1), (28, 4), (30, 2)] {
        let mut stale = body.clone();
        stale[at] = value;
        assert_eq!(broker.host_step_bytes(&envelope(2, &stale)), 1);
        assert_eq!(broker.output(), envelope(106, &[]));
    }
    let mut unkeyed = body.clone();
    unkeyed.drain(30..38);
    unkeyed[28] = 0;
    assert_eq!(broker.host_step_bytes(&envelope(2, &unkeyed)), 1);
    assert_eq!(broker.output(), envelope(106, &[]));
    let reply = envelope(2, &body);
    assert_eq!(broker.host_step_bytes(&reply), 1);
    assert_eq!(broker.output()[6], 102);
    let mut finish = broker.output()[12..48].to_vec();
    finish.extend([0; 5]);
    assert_eq!(broker.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(broker.output()[6], 104);
    assert_eq!(broker.host_step_bytes(&reply), 1);
    assert_eq!(broker.output(), envelope(106, &[]));
}

#[test]
fn unsupported_intent_fails_before_application() {
    let mut b = bound();
    assert_eq!(b.host_step_bytes(&prepare(&[2, 42, 0, 0, 0])), 1);
    assert_eq!(b.output()[6], 105);
    assert_eq!(b.dom_state().unwrap().node_count(), 0);
    assert!(!b.dom_state().unwrap().is_actor_live(0));
}
#[test]
fn early_swap_does_not_publish_or_consume_a_turn() {
    let mut b = Broker::new();
    let mut request = bind();
    request[20] = 130;
    assert_eq!(b.host_step_bytes(&request), 1);
    let mut check = vec![17];
    check.extend(&b.output()[16..36]);
    let root = [2, 0, 0, 0, 97, 48, 1, 0, 0, 0, 0, 0, 0, 0];
    check.extend(counted(&root));
    assert_eq!(b.host_step_bytes(&envelope(4, &check)), 1);
    assert_eq!(b.output(), envelope(104, &[]));
    check[29] = 98;
    assert_eq!(b.host_step_bytes(&envelope(4, &check)), 1);
    assert_eq!(b.output()[6], 107);
    assert_eq!(b.dom_state().unwrap().node_count(), 0);
    assert_eq!(b.hydration_begin(1), 1);
}

fn begin_hydrate(strict: bool) -> (Broker, Vec<u8>) {
    let mut b = Broker::new();
    let mut request = bind();
    request[20] = if strict { 130 } else { 2 };
    assert_eq!(b.host_step_bytes(&request), 1);
    let owner = b.output()[16..36].to_vec();
    assert_eq!(b.hydration_begin(1), 1);
    (b, owner)
}

fn hydration_frame(owner: &[u8], mode: u8, patch: bool, effect: &[u8]) -> Vec<u8> {
    let mut frame = b"MRFW".to_vec();
    frame.extend(u32::from(patch).to_le_bytes());
    if patch {
        frame.extend([14, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 65, 0, 0, 0, 0]);
    }
    frame.extend(u32::from(!effect.is_empty()).to_le_bytes());
    frame.extend(effect);
    frame.extend([0; 28]);
    envelope(
        2,
        &[owner, &1u64.to_le_bytes(), &[mode, 0], &counted(&frame)].concat(),
    )
}

#[test]
fn inspection_and_adoption_publish_only_on_ack_and_grant_work_only_after_confirmation() {
    for approve in [false, true] {
        let (mut b, owner) = begin_hydrate(true);
        let held = envelope(4, &[&[13][..], &owner].concat());
        assert_eq!(
            b.host_step_bytes(&hydration_frame(
                &owner,
                2,
                false,
                &[3, 42, 0, 0, 0, 10, 0, 0, 0]
            )),
            1
        );
        assert_eq!(b.output(), envelope(104, &[0; 28]));
        assert_eq!(b.host_step_bytes(&hydration_frame(&owner, 1, true, &[])), 1);
        assert_eq!(b.output()[6], 103);
        let mut adopt = b.output()[12..48].to_vec();
        let root = [2, 0, 0, 0, 97, 48, 1, 0, 0, 0, 0, 0, 0, 0];
        adopt.extend(1u32.to_le_bytes());
        adopt.extend(counted(&root));
        let mut wrong = adopt.clone();
        wrong[28] ^= 1;
        assert_eq!(b.host_step_bytes(&envelope(6, &wrong)), 1);
        assert_eq!(b.output(), envelope(106, &[]));
        assert_eq!(b.dom_state().unwrap().node_count(), 0);
        assert_eq!(b.host_step_bytes(&envelope(6, &adopt)), 1);
        assert_eq!(b.output()[6], 102);
        let mut ack = b.output()[12..48].to_vec();
        ack.extend([1, 0, 0, 0, 0]);
        assert_eq!(b.dom_state().unwrap().node_count(), 0);
        assert!(b.hydration_mark_actor_bound(0) < 0);
        assert_eq!(b.host_step_bytes(&envelope(3, &ack)), 1);
        assert_eq!(b.dom_state().unwrap().node_count(), 1);
        assert_eq!(&b.output()[48..], &[0; 4]);
        assert_eq!(b.hydration_mark_actor_bound(0), 1);
        assert_eq!(b.host_step_bytes(&held), 1);
        assert_eq!(b.output(), envelope(106, &[]));
        assert_eq!(b.hydration_confirm(approve), i32::from(approve));
        assert_eq!(b.host_step_bytes(&held), 1);
        if approve {
            assert_eq!(
                b.output(),
                envelope(
                    104,
                    &[1, 0, 0, 0, 3, 0, 8, 0, 0, 0, 1, 0, 0, 0, 10, 0, 0, 0]
                )
            );
        } else {
            assert_eq!(b.output(), envelope(106, &[]));
        }
        assert_eq!(b.host_step_bytes(&held), 1);
        assert_eq!(b.output(), envelope(106, &[]));
    }
}

#[test]
fn replay_identity_and_replacement_are_scoped_to_one_generation() {
    for strict in [false, true] {
        let (mut b, owner) = begin_hydrate(strict);
        let mut effect = vec![1, 7, 0, 0, 0, 0, 0, 0, 0, 0];
        effect.extend(counted(b"load"));
        effect.extend(counted(b"{}"));
        assert_eq!(
            b.host_step_bytes(&hydration_frame(&owner, 2, false, &effect)),
            1
        );
        let lookup = |id: u32, body: &[u8]| {
            let mut payload = id.to_le_bytes().to_vec();
            payload.extend(counted(b"load"));
            payload.extend(counted(body));
            envelope(
                4,
                &[&[12][..], &owner, &1u64.to_le_bytes(), &counted(&payload)].concat(),
            )
        };
        for req in [lookup(8, b"{}"), lookup(7, b"[]")] {
            assert_eq!(b.host_step_bytes(&req), 1);
            assert_eq!(b.output(), envelope(107, &[]));
        }
        assert_eq!(b.host_step_bytes(&lookup(0, b"{}")), 1);
        assert_eq!(b.output(), envelope(104, &[7, 0, 0, 0, 0]));
        assert_eq!(b.host_step_bytes(&lookup(7, b"{}")), 1);
        assert_eq!(b.output(), envelope(107, &[]));
        let replace = envelope(4, &[&[14][..], &owner, &[0; 4]].concat());
        assert_eq!(b.host_step_bytes(&replace), 1);
        if strict {
            assert_eq!(b.output(), envelope(106, &[]));
        } else {
            assert_eq!(b.output()[6], 101);
            assert_eq!(b.output()[24], 2);
            assert_eq!(b.host_step_bytes(&replace), 1);
            assert_eq!(b.output(), envelope(106, &[]));
        }
    }
}
