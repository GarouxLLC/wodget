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

fn check_counts(b: &mut Broker, effects: u32, totals: [u64; 4]) {
    let mut body = effects.to_le_bytes().to_vec();
    body.extend(totals.into_iter().flat_map(u64::to_le_bytes));
    assert_eq!(b.host_step_bytes(&envelope(4, &[2])), 1);
    assert_eq!(b.output(), envelope(104, &body));
}

fn push_name(dst: &mut Vec<u8>, name: &str, id: u32) {
    dst.extend(1u32.to_le_bytes());
    dst.extend(counted(name.as_bytes()));
    dst.extend(id.to_le_bytes());
}

fn relay_session() -> (Broker, Vec<u8>) {
    registered_session(None)
}
fn registered_session(routes: Option<&[u8]>) -> (Broker, Vec<u8>) {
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
    body.push(if routes.is_some() { 4 } else { 3 });
    body.extend(counted(&names));
    if let Some(net) = routes {
        body.extend(counted(net));
    }
    body.extend(counted(&slots));
    assert_eq!(b.host_step_bytes(&envelope(1, &body)), 1);
    let writer = b.output()[36..56].to_vec();
    (b, writer)
}

fn commit_frame(b: &mut Broker, owner: &[u8], turn: u64, intents: &[Vec<u8>]) {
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
}
fn commit_intents(b: &mut Broker, owner: &[u8], turn: u64, intents: &[Vec<u8>]) -> u64 {
    commit_frame(b, owner, turn, intents);
    assert_eq!(&b.output()[65..], &[0; 4]);
    u64::from_le_bytes(b.output()[57..65].try_into().unwrap())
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
        check_counts(&mut b, 0, [0; 4]);
    }
}

fn slots() -> Vec<u8> {
    // Single actor, default slot 1 named a0, no parent or nested pairs.
    vec![
        1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 97, 48, 0, 0, 0, 0,
    ]
}

fn bind() -> Vec<u8> {
    let mut body = vec![1, 0, 0, 0, 0, 0, 0, 0, 2];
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
fn work_prefix_preserves_every_counter_after_a_truncated_finish() {
    let mut b = bound();
    let mut message = prepare(&[3, 42, 0, 0, 0, 10, 0, 0, 0]);
    // Distinct nonzero bytes catch a shifted, dropped or reversed word.
    let counters: [u8; 28] = std::array::from_fn(|i| (i as u8) + 1);
    message
        .last_chunk_mut::<28>()
        .unwrap()
        .copy_from_slice(&counters);
    assert_eq!(b.host_step_bytes(&message), 1);
    let mut finish = b.output()[12..48].to_vec();
    finish.extend([1, 0, 0, 0, 0]);
    for i in 0..finish.len() {
        assert!(b.host_step_bytes(&envelope(3, &finish[..i])) < 0);
        assert!(b.output().is_empty());
        assert_eq!(b.dom_state().unwrap().node_count(), 0);
    }
    // Exercise every byte, including the high words of each u64. No
    // mismatched ticket may consume the pending frame or its timer.
    for offset in 0..36 {
        let mut stale = finish.clone();
        stale[offset] ^= 0x80;
        assert_eq!(b.host_step_bytes(&envelope(3, &stale)), 1);
        assert_eq!(b.output(), envelope(106, &[]));
        assert_eq!(b.dom_state().unwrap().node_count(), 0);
    }
    assert_eq!(b.host_step_bytes(&envelope(3, &finish)), 1);
    let mut expected = vec![1, 0, 0, 0];
    expected.extend(counters);
    expected.extend(1u32.to_le_bytes());
    expected.extend_from_slice(&counters[20..28]);
    expected.push(3);
    expected.extend([1, 0, 0, 0, 3, 0, 8, 0, 0, 0, 1, 0, 0, 0, 10, 0, 0, 0]);
    assert_eq!(b.output(), envelope(104, &expected));
    let totals = [0, 16, 20, 24].map(|start| {
        u64::from(u32::from_le_bytes(
            counters[start..start + 4].try_into().unwrap(),
        ))
    });
    check_counts(&mut b, 1, totals);
    let mut detached = vec![0];
    detached.extend(totals.into_iter().flat_map(u64::to_le_bytes));
    assert_eq!(b.host_step_bytes(&envelope(5, &[0; 5])), 1);
    assert_eq!(b.output(), envelope(108, &detached));
    assert_eq!(b.host_step_bytes(&envelope(4, &[2])), 1);
    assert_eq!(b.output(), envelope(106, &[]));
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
        &b.output()[57..],
        &[1, 0, 0, 0, 3, 0, 8, 0, 0, 0, 1, 0, 0, 0, 10, 0, 0, 0]
    );
    assert_eq!(b.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(b.output(), envelope(106, &[]));
}

#[test]
fn reject_mixed_protocols_and_bad_inputs_without_stale_output() {
    let mut retired = bind();
    retired[20] = 1;
    let mut fresh = Broker::new();
    assert!(fresh.host_step_bytes(&retired) < 0);
    assert!(fresh.output().is_empty());
    assert_eq!(fresh.host_step_bytes(&bind()), 1);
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
fn range_keeps_the_validated_attribute_name_and_host_listener() {
    for len in [1023usize, 1024, 65536] {
        let request = bind();
        let mut b = Broker::new();
        assert_eq!(b.host_step_bytes(&request), 1);
        let mut frame = b"MRFW".to_vec();
        frame.extend(3u32.to_le_bytes());
        frame.extend([1, 2, 0, 0, 0]);
        frame.extend(counted(b"div"));
        frame.push(0);
        let value = "a".repeat(len.min(4096));
        let json = format!("\"{}\"", "é".repeat((len - 2) / 2));
        let mut expected = Vec::new();
        for (tag, name, listener, text) in [
            (4u8, "title", None, value.as_str()),
            (13, "render_board", Some(51u32), json.as_str()),
        ] {
            frame.push(tag);
            let mut prefix = 2u32.to_le_bytes().to_vec();
            prefix.extend(counted(name.as_bytes()));
            if let Some(id) = listener {
                prefix.extend(id.to_le_bytes());
            }
            frame.extend(&prefix);
            let start = frame.len() + 4;
            frame.extend(counted(text.as_bytes()));
            let wire = if text.len() >= 1024 {
                prefix.extend((start as u32).to_le_bytes());
                prefix.extend((text.len() as u32).to_le_bytes());
                0x100 | u16::from(tag)
            } else {
                prefix.extend(counted(text.as_bytes()));
                u16::from(tag)
            };
            expected.push((wire, prefix));
        }
        frame.extend([0; 32]);
        let mut body = prepare(&[])[12..42].to_vec();
        body.extend(counted(&frame));
        assert_eq!(b.host_step_bytes(&envelope(2, &body)), 1);
        assert_eq!(
            b.output()[6],
            102,
            "length {len} status {:?}",
            &b.output()[32..40]
        );
        let mut ops = &b.output()[52..];
        for i in 0..3usize {
            let size = u32::from_le_bytes(ops[2..6].try_into().unwrap()) as usize;
            assert_eq!(&ops[6..10], &(i as u32).to_le_bytes());
            if i > 0 {
                let (wire, payload) = &expected[i - 1];
                assert_eq!(&ops[..2], &wire.to_le_bytes());
                assert_eq!(&ops[10..6 + size], payload);
            }
            ops = &ops[6 + size..];
        }
        assert!(ops.is_empty());
    }
}

#[test]
fn published_counters_are_actor_local_and_reset_without_losing_the_sibling() {
    let (mut b, owner) = relay_session();
    let sibling = b.output()[16..36].to_vec();
    let mut previous = [0; 4];
    let mut publish =
        |binding: &[u8], turn: u64, counters: [u32; 7], expected: [u32; 3], totals: [u64; 4]| {
            let mut frame = b"MRFW".to_vec();
            frame.extend([0; 8]);
            frame.extend(counters.into_iter().flat_map(u32::to_le_bytes));
            let mut input = binding.to_vec();
            input.extend(turn.to_le_bytes());
            input.extend([0; 2]);
            input.extend(counted(&frame));
            assert_eq!(b.host_step_bytes(&envelope(2, &input)), 1);
            assert_eq!(b.output()[6], 102);
            let mut ack = b.output()[12..48].to_vec();
            check_counts(&mut b, 0, previous);
            ack.extend([0; 5]);
            let valid = envelope(3, &ack);
            ack[28] ^= 1;
            assert_eq!(b.host_step_bytes(&envelope(3, &ack)), 1);
            assert_eq!(b.output(), envelope(106, &[]));
            assert_eq!(b.host_step_bytes(&valid), 1);
            let mut work = vec![0; 4];
            work.extend(counters.into_iter().flat_map(u32::to_le_bytes));
            work.extend([0; 4]);
            work.extend(expected[0].to_le_bytes());
            work.extend(expected[1].to_le_bytes());
            work.push(expected[2] as u8);
            work.extend([0; 12]);
            assert_eq!(b.output(), envelope(104, &work));
            assert_eq!(b.host_step_bytes(&valid), 1);
            assert_eq!(b.output(), envelope(106, &[]));
            check_counts(&mut b, 0, totals);
            previous = totals;
        };
    let max = u64::from(u32::MAX);
    publish(
        &owner,
        1,
        [3, 1, 2, 3, u32::MAX, 9, 7],
        [9, 7, 2],
        [3, max, 9, 7],
    );
    publish(
        &sibling,
        1,
        [8, 9, 8, 7, 5, 2, 6],
        [2, 6, 2],
        [11, max + 5, 11, 13],
    );
    publish(
        &owner,
        2,
        [2, 4, 5, 6, 1, 10, 7],
        [1, 0, 2],
        [10, 6, 12, 13],
    );
    publish(
        &owner,
        3,
        [2, 3, 4, 5, 2, 10, 7],
        [0, 0, 0],
        [10, 7, 12, 13],
    );
    publish(&owner, 4, [0, 0, 0, 0, 0, 3, 1], [3, 1, 2], [8, 5, 5, 7]);
    publish(&sibling, 2, [0; 7], [0, 0, 0], [0, 0, 3, 1]);
}

#[test]
fn nested_input_binds_both_the_writer_ticket_and_the_focus_target() {
    let (mut b, writer) = relay_session();
    let target = b.output()[16..36].to_vec();
    let mut body = writer;
    body.extend(1u64.to_le_bytes());
    body.extend([0; 2]);
    let mut frame = b"MRFW".to_vec();
    frame.extend([0; 36]);
    body.extend(counted(&frame));
    assert_eq!(b.host_step_bytes(&envelope(2, &body)), 1);
    assert_eq!(b.output()[6], 102);
    let mut finish = b.output()[12..48].to_vec();
    let mut input = vec![22];
    input.extend(&finish);
    input.extend(&target);
    input.extend(5u32.to_le_bytes());
    input.extend(255u32.to_le_bytes());
    input.push(0);
    finish.extend([0; 5]);
    for i in 1..input.len() {
        assert!(b.host_step_bytes(&envelope(4, &input[..i])) < 0);
        assert!(b.output().is_empty());
    }
    for offset in [1, 9, 13, 21, 29, 37, 45, 49] {
        let mut stale = input.clone();
        stale[offset] ^= 1;
        if offset == 45 {
            stale[offset] = 2;
        }
        stale.extend(b"focus");
        assert_eq!(b.host_step_bytes(&envelope(4, &stale)), 1);
        assert_eq!(b.output(), envelope(106, &[]));
    }
    for name in ["focus", "blur", "focusin", "focusout", "focuswithin"] {
        let mut request = input.clone();
        request.extend(name.as_bytes());
        assert_eq!(b.host_step_bytes(&envelope(4, &request)), 1);
        assert_eq!(b.output(), envelope(104, &[]));
    }
    assert_eq!(b.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(b.output()[6], 104);
    input.extend(b"click");
    assert_eq!(b.host_step_bytes(&envelope(4, &input)), 1);
    assert_eq!(b.output(), envelope(106, &[]));
    assert!(b.dom_state().is_some());
}

#[test]
fn interrupted_writes_cannot_publish_even_if_the_rejection_is_ignored() {
    for (listener, queued, cancelable, name) in [
        (0u32, 0u32, 0, "focus"),
        (42, 256, 0, "blur"),
        (42, 0, 1, "focus"),
        (42, 0, 0, "click"),
        (42, 0, 0, "focusin-extra"),
    ] {
        let mut b = Broker::new();
        let request = bind();
        assert_eq!(b.host_step_bytes(&request), 1);
        assert_eq!(
            b.host_step_bytes(&prepare(&[3, 42, 0, 0, 0, 10, 0, 0, 0])),
            1
        );
        assert_eq!(b.output()[6], 102);
        let mut finish = b.output()[12..48].to_vec();
        let mut input = vec![22];
        input.extend(&finish);
        input.extend(&finish[..20]);
        input.extend(listener.to_le_bytes());
        input.extend(queued.to_le_bytes());
        input.push(cancelable);
        input.extend(name.as_bytes());
        assert_eq!(b.host_step_bytes(&envelope(4, &input)), 1);
        assert_eq!(b.output(), envelope(107, &[0; 32]));
        finish.extend([1, 0, 0, 0, 0]);
        assert_eq!(b.host_step_bytes(&envelope(3, &finish)), 1);
        assert_eq!(b.output(), envelope(106, &[]));
        assert!(b.dom_state().is_none());
    }
}

#[test]
fn live_csr_empty_frame_and_rejected_rebind() {
    let request = bind();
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
    assert_eq!(broker.output(), envelope(104, &[0; 49]));
    assert_eq!(broker.host_step_bytes(&envelope(2, &body)), 1);
    assert_eq!(broker.output(), envelope(106, &[]));
}

#[test]
fn planned_actor_receipts_preserve_envelopes_and_bind_names() {
    let mut b = Broker::new();
    let mut input = counted(b"bounded");
    input.push(0);
    input.extend(1u32.to_le_bytes());
    input.extend(0u32.to_le_bytes());
    for s in ["demo", "demo", "0"] {
        input.extend(counted(s.as_bytes()))
    }
    input.push(0);
    input.extend(1u32.to_le_bytes());
    input.extend(counted(&[b'a'; 64]));
    input.extend(88u32.to_le_bytes());
    input.push(0);
    input.extend(1u32.to_le_bytes());
    input.extend(16u32.to_le_bytes());
    input.push(1);
    input.extend([1; 16]);
    let mut bad = input.clone();
    *bad.last_mut().unwrap() = 0;
    assert_eq!(b.host_step_bytes(&envelope(10, &bad)), 1);
    assert_eq!(
        b.output(),
        envelope(
            107,
            &counted(b"actor module missing required export actor_deliver_invalidation")
        )
    );
    assert_eq!(b.host_step_bytes(&envelope(10, &input)), 1);
    assert_eq!(b.output(), envelope(104, &[16, 0, 0, 0, 16, 0, 0, 0, 0]));
    let bind_names = |name: &[u8]| {
        let mut slots = u32::MAX.to_le_bytes().to_vec();
        slots.extend(1u32.to_le_bytes());
        slots.extend(counted(name));
        slots.extend(counted(b"[]"));
        let mut body = vec![1, 0, 0, 0, 0, 0, 0, 0, 2];
        body.extend(counted(&slots));
        envelope(1, &body)
    };
    assert_eq!(b.host_step_bytes(&bind_names(b"other")), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&bind_names(b"demo")), 1);
    assert_eq!(b.output()[6], 101);
    assert_eq!(
        b.host_step_bytes(&prepare(&[3, 42, 0, 0, 0, 10, 0, 0, 0])),
        1
    );
    let mut finish = b.output()[12..48].to_vec();
    finish.extend([1, 0, 0, 0, 0]);
    assert_eq!(b.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(&b.output()[57..65], &2u64.to_le_bytes());
    let fire = envelope(13, &[1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(b.host_step_bytes(&fire), 1);
    assert_eq!(&b.output()[12..20], &2u64.to_le_bytes());
    assert_eq!(b.host_step_bytes(&fire), 1);
    assert_eq!(b.output(), envelope(106, &[]));
}

#[test]
fn live_timers_use_opaque_handles_and_claim_exactly_once() {
    let request = bind();
    let mut broker = Broker::new();
    assert_eq!(broker.host_step_bytes(&request), 1);
    let owner = broker.output()[16..36].to_vec();
    let fire = envelope(4, &[1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        broker.host_step_bytes(&prepare(&[3, 42, 0, 0, 0, 10, 0, 0, 0])),
        1
    );
    let mut finish = broker.output()[12..48].to_vec();
    finish.extend([1, 0, 0, 0, 0]);
    assert_eq!(broker.host_step_bytes(&fire), ERR_PROTOCOL);
    assert_eq!(broker.host_step_bytes(&envelope(3, &finish)), 1);
    assert_eq!(broker.output()[56], 3, "patch commits and reconciles");
    assert_eq!(
        &broker.output()[57..],
        &[1, 0, 0, 0, 3, 0, 8, 0, 0, 0, 1, 0, 0, 0, 10, 0, 0, 0]
    );
    check_counts(&mut broker, 1, [0; 4]);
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
    check_counts(&mut broker, 0, [0; 4]);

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
    let mut unknown = vec![1, 42, 0, 0, 0, 1, 0, 0, 0, 0];
    unknown.extend(counted(b"unregistered"));
    unknown.extend(counted(b"{}"));
    assert_eq!(b.host_step_bytes(&prepare(&unknown)), 1);
    assert_eq!(b.output()[6], 105);
    assert_eq!(b.dom_state().unwrap().node_count(), 0);
    assert!(!b.dom_state().unwrap().is_actor_live(0));
}
#[test]
fn prebind_swaps_survive_preload_without_publishing_and_stop_at_bind() {
    let mut b = Broker::new();
    let mut table = slots();
    table[21..23].copy_from_slice(b"xy");
    let register = envelope(7, &counted(&table));
    let root = [2, 0, 0, 0, b'x', b'y', 1, 0, 0, 0, 0, 0, 0, 0];
    let check = envelope(8, &counted(&root));
    assert_eq!(b.host_step_bytes(&check), ERR_PROTOCOL);
    assert!(b.host_step_bytes(&envelope(7, &counted(&table[..22]))) < 0);
    assert_eq!(b.host_step_bytes(&register), 1);
    assert_eq!(b.output(), envelope(104, &[]));
    assert_eq!(
        b.host_step_bytes(&envelope(7, &counted(&slots()))),
        ERR_PROTOCOL
    );
    for index in [4, 6, 10] {
        let mut bad = root;
        bad[index] ^= 1;
        assert_eq!(b.host_step_bytes(&envelope(8, &counted(&bad))), 1);
        assert_eq!(b.output()[6], 107);
        assert_eq!(b.host_step_bytes(&check), 1);
        assert_eq!(b.output(), envelope(104, &[]));
        assert!(b.dom_state().is_none());
    }
    assert!(b.init_bytes(&[]) < 0);
    assert_eq!(b.host_step_bytes(&check), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&register), 1);
    let policy = fetch_boundary_checked::effect_plan::Policy {
        declared: vec![],
        approved: vec![],
    };
    let init = fetch_broker_wasm::wire::encode_init(1, 1, 10000, &policy, &[]);
    assert_eq!(b.init_bytes(&init), 0);
    assert_eq!(b.host_step_bytes(&register), 1);
    assert_eq!(b.output(), envelope(106, &[]));
    assert_eq!(b.host_step_bytes(&check), 1);
    assert_eq!(b.output(), envelope(104, &[]));
    assert!(b.dom_state().is_none());
    assert_eq!(b.host_step_bytes(&bind()), 1);
    for late in [&check, &register] {
        assert_eq!(b.host_step_bytes(late), 1);
        assert_eq!(b.output(), envelope(106, &[]));
    }
    assert_eq!(b.dom_state().unwrap().node_count(), 0);

    let mut restarted = Broker::new();
    assert_eq!(restarted.host_step_bytes(&register), 1);
    assert_eq!(restarted.init_bytes(&init), 0);
    assert_eq!(restarted.init_bytes(&init), 0);
    assert_eq!(restarted.host_step_bytes(&check), ERR_PROTOCOL);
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

fn replay_plan(owner: &[u8], records: &[u8]) -> Vec<u8> {
    envelope(
        2,
        &[owner, &1u64.to_le_bytes(), &[3, 0], &counted(records)].concat(),
    )
}

#[test]
fn strict_preflight_requires_all_slots_in_order_before_any_actor_prepare() {
    use fetch_broker_wasm::dom_broker::{DomSlotDecl, InitDomSlotsInput, encode_init_dom_slots};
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
    body.push(130);
    body.extend(counted(&slots));
    let mut b = Broker::new();
    assert_eq!(b.host_step_bytes(&envelope(1, &body)), 1);
    let first = b.output()[16..36].to_vec();
    let last = b.output()[36..56].to_vec();
    assert_eq!(b.hydration_begin(2), 1);
    let start = hydration_frame(&first, 2, false, &[]);
    let inspect = hydration_frame(&first, 1, true, &[]);
    let empty = replay_plan(&first, &[0; 8]);
    assert_eq!(
        b.host_step_bytes(&replay_plan(&last, &[0; 8])),
        ERR_PROTOCOL
    );
    assert_eq!(b.host_step_bytes(&empty), 1);
    assert_eq!(b.host_step_bytes(&empty), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&start), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&inspect), ERR_PROTOCOL);
    for (ids, inconsistent) in [
        (vec![(5u32, 1u32), (5, 2)], true),
        (vec![(5, 1), (5, 0)], true),
        (vec![(5, 0), (5, 1)], true),
        (vec![(5, 1), (6, 1), (5, 1)], false),
        (vec![(5, 1), (0, 0), (5, 1)], false),
    ] {
        let mut records = (ids.len() as u32).to_le_bytes().to_vec();
        for (id, tx) in ids {
            records.push(1);
            records.extend(id.to_le_bytes());
            records.extend(tx.to_le_bytes());
        }
        records.extend([0; 4]);
        assert_eq!(b.host_step_bytes(&replay_plan(&last, &records)), 1);
        assert_eq!(
            b.output(),
            envelope(107, &[u8::from(inconsistent), 5, 0, 0, 0])
        );
        assert_eq!(b.host_step_bytes(&start), ERR_PROTOCOL);
    }
    let valid = [
        2, 0, 0, 0, 1, 5, 0, 0, 0, 7, 0, 0, 0, 1, 5, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0,
    ];
    for n in 0..valid.len() {
        assert!(b.host_step_bytes(&replay_plan(&last, &valid[..n])) < 0);
    }
    assert_eq!(b.host_step_bytes(&replay_plan(&last, &valid)), 1);
    assert_eq!(b.output(), envelope(104, &[1, 0, 0, 0, 2, 0, 0, 0]));
    assert_eq!(
        b.host_step_bytes(&hydration_frame(&last, 2, false, &[])),
        ERR_PROTOCOL
    );
    assert_eq!(b.host_step_bytes(&start), 1);
    assert_eq!(b.host_step_bytes(&start), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&inspect), 1);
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

fn bound_strict() -> (Broker, Vec<u8>) {
    let (mut b, owner) = begin_hydrate(true);
    assert_eq!(b.host_step_bytes(&replay_plan(&owner, &[0; 8])), 1);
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
    assert_eq!(&b.output()[57..], &[0; 4]);
    assert_eq!(b.hydration_mark_actor_bound(0), 1);
    assert_eq!(b.host_step_bytes(&held), 1);
    assert_eq!(b.output(), envelope(106, &[]));
    (b, held)
}

fn edits(phase: u8, rows: &[(u8, u32)]) -> Vec<u8> {
    let mut data = vec![23, phase];
    data.extend((rows.len() as u32).to_le_bytes());
    for &(kind, len) in rows {
        data.push(kind);
        data.extend(len.to_le_bytes());
    }
    envelope(4, &data)
}

#[test]
fn strict_edit_release_requires_three_full_ordered_snapshots() {
    for bad in [
        edits(1, &[]),
        edits(3, &[]),
        envelope(4, &[23, 2, 1, 0, 0, 0]),
        edits(2, &[(3, 0)]),
        edits(2, &[(2, 1)]),
        edits(2, &[(1, u32::MAX)]),
        edits(2, &[(0, 65537)]),
        edits(2, &[(0, 0); 257]),
    ] {
        let (mut b, held) = bound_strict();
        assert_eq!(b.host_step_bytes(&edits(1, &[(0, 0), (1, 4), (2, 0)])), 1);
        assert_eq!(b.output(), envelope(104, &68u32.to_le_bytes()));
        b.host_step_bytes(&bad);
        assert_ne!(b.output().get(6), Some(&104));
        for phase in 2..=3 {
            b.host_step_bytes(&edits(phase, &[]));
        }
        assert_eq!(b.hydration_confirm(true), 0);
        assert_eq!(b.host_step_bytes(&held), 1);
        assert_eq!(b.output(), envelope(106, &[]));
    }
    for last in 0..=2 {
        let (mut b, _) = bound_strict();
        for phase in 1..=last {
            assert_eq!(b.host_step_bytes(&edits(phase, &[])), 1);
        }
        assert_eq!(b.hydration_confirm(true), 0);
    }
}

#[test]
fn inspection_and_adoption_publish_only_on_ack_and_grant_work_only_after_confirmation() {
    for approve in [false, true] {
        let (mut b, held) = bound_strict();
        for phase in 1..=3 {
            assert_eq!(b.host_step_bytes(&edits(phase, &[(0, 256); 256])), 1);
            assert_eq!(b.output(), envelope(104, &65536u32.to_le_bytes()));
        }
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

fn host_registration(ops: &[(&str, &str)], uses: &[&[&str]]) -> Vec<u8> {
    let mut bytes = (uses.len() as u32).to_le_bytes().to_vec();
    bytes.extend((ops.len() as u32).to_le_bytes());
    for &(name, adapter) in ops {
        bytes.extend(counted(name.as_bytes()));
        bytes.extend(counted(adapter.as_bytes()));
    }
    for actor in uses {
        bytes.extend((actor.len() as u32).to_le_bytes());
        for name in *actor {
            bytes.extend(counted(name.as_bytes()));
        }
    }
    bytes
}

#[test]
fn registered_host_ids_are_canonical_scoped_and_immutable() {
    let ops = [
        ("watch", "history_watch"),
        ("copy", "clipboard_write"),
        ("load", "session_info"),
    ];
    let bytes = host_registration(&ops, &[&["load", "watch"], &["copy", "watch"]]);
    let decoded = fetch_broker_wasm::unified::decode_host_registration(&bytes).unwrap();
    let rows = decoded
        .op_meta
        .iter()
        .map(|op| (op.op_kind, op.replay_class))
        .collect::<Vec<_>>();
    assert_eq!(rows, [(3, 1), (1, 0), (2, 2)]);
    let mut b = Broker::new();
    assert_eq!(b.register_host_operations_bytes(&bytes), 1);
    assert_eq!(b.output(), &[3, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0]);
    assert_eq!(
        b.register_host_operations_bytes(&host_registration(&ops, &[&["copy"], &[]])),
        ERR_PROTOCOL
    );
    assert!(b.output().is_empty());
    for (actor, row) in [[0, 1, 1], [1, 0, 1]].into_iter().enumerate() {
        for (i, allowed) in row.into_iter().enumerate() {
            assert_eq!(
                b.admit_host_op_cached(actor as u32, i as u32 + 1, 0),
                allowed
            );
        }
    }
    assert_eq!(b.admit_host_op_cached(0, 2, 1), 0);
    assert_eq!(
        b.host_step_bytes(&bind()),
        ERR_PROTOCOL,
        "actor count mismatch"
    );
    let mut single = Broker::new();
    let request = bind();
    assert_eq!(single.host_step_bytes(&request), 1);
    assert_eq!(single.register_host_operations_bytes(&bytes), ERR_PROTOCOL);
    assert!(single.output().is_empty());
}

#[test]
fn host_registration_bounds_are_inclusive_and_grants_are_counted_across_rows() {
    use fetch_broker_wasm::unified::{
        MAX_HOST_OP_NAME_BYTES, MAX_INPUT_BYTES, MAX_VEC_LEN, decode_host_registration,
    };
    let adapter = "session_info";
    let longest = "x".repeat(MAX_HOST_OP_NAME_BYTES);
    let ops = [(longest.as_str(), adapter)];
    let row = [longest.as_str()];
    assert!(decode_host_registration(&host_registration(&ops, &[&row])).is_ok());

    let rows = vec![&[][..]; MAX_VEC_LEN];
    assert!(decode_host_registration(&host_registration(&[], &rows)).is_ok());
    let mut extra_actor = rows;
    extra_actor.push(&[]);
    assert!(decode_host_registration(&host_registration(&[], &extra_actor)).is_err());

    let names: Vec<_> = (0..MAX_VEC_LEN).map(|i| format!("op{i}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let mut ops: Vec<_> = names.iter().map(|&name| (name, adapter)).collect();
    let full = host_registration(&ops, &[&names, &[]]);
    assert_eq!(
        decode_host_registration(&full).unwrap().grants.len(),
        MAX_VEC_LEN
    );
    assert!(decode_host_registration(&host_registration(&ops, &[&names, &names[..1]])).is_err());
    ops.push(("extra", adapter));
    assert!(decode_host_registration(&host_registration(&ops, &[&[]])).is_err());

    // One empty actor row and two counts take 12 bytes. Fill the rest
    // with valid distinct names so the overrun has no other error.
    let payload = MAX_INPUT_BYTES - 12;
    let mut names: Vec<_> = (0..MAX_VEC_LEN)
        .map(|i| {
            let record = payload / MAX_VEC_LEN + usize::from(i < payload % MAX_VEC_LEN);
            format!("{i:0width$}", width = record - 8 - adapter.len())
        })
        .collect();
    for extra in 0..=1 {
        let ops: Vec<_> = names.iter().map(|name| (name.as_str(), adapter)).collect();
        let bytes = host_registration(&ops, &[&[]]);
        assert_eq!(bytes.len(), MAX_INPUT_BYTES + extra);
        assert_eq!(decode_host_registration(&bytes).is_ok(), extra == 0);
        names[0].push('x');
    }
}

#[test]
fn malformed_host_registrations_do_not_install_partial_policy() {
    let ops = [("load", "session_info")];
    let valid = host_registration(&ops, &[&["load"]]);
    let mut invalid = vec![
        host_registration(&ops, &[]),
        host_registration(&ops, &[&["absent"]]),
        host_registration(&ops, &[&["load", "load"]]),
        host_registration(&[ops[0], ops[0]], &[&["load"]]),
        host_registration(&[("load", "invented")], &[&["load"]]),
        host_registration(&[(" load", "session_info")], &[&[]]),
        host_registration(&[(&"a".repeat(257), "session_info")], &[&[]]),
        [valid.clone(), vec![0]].concat(),
        [1, 0, 0, 0, 1, 16, 0, 0].to_vec(),
    ];
    let mut malformed = valid.clone();
    malformed[12] = 0xff;
    invalid.push(malformed);
    let mut b = Broker::new();
    for input in invalid
        .iter()
        .map(Vec::as_slice)
        .chain((0..valid.len()).map(|end| &valid[..end]))
    {
        assert!(b.register_host_operations_bytes(input) < 0);
        assert!(b.output().is_empty());
        assert!(b.admit_host_op_cached(0, 1, 0) < 0);
    }
    assert_eq!(b.register_host_operations_bytes(&valid), 1);
    assert_eq!(b.output(), &[1, 0, 0, 0]);
}

#[test]
fn replay_identity_and_replacement_are_scoped_to_one_generation() {
    for strict in [false, true] {
        let mut b = Broker::new();
        let init = host_registration(&[("load", "session_info")], &[&["load"]]);
        assert_eq!(b.register_host_operations_bytes(&init), 1);
        let mut request = bind();
        request[20] = if strict { 130 } else { 2 };
        assert_eq!(b.host_step_bytes(&request), 1);
        let owner = b.output()[16..36].to_vec();
        assert_eq!(b.hydration_begin(1), 1);
        let mut effect = vec![1, 7, 0, 0, 0, 0, 0, 0, 0, 0];
        let plan = replay_plan(&owner, &[0, 0, 0, 0, 1, 0, 0, 0, 0]);
        if strict {
            assert_eq!(b.host_step_bytes(&plan), 1);
        }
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
            payload.extend(counted(b"ok"));
            payload.extend(counted(b""));
            payload.extend(counted(b"{}"));
            envelope(
                4,
                &[&[12][..], &owner, &1u64.to_le_bytes(), &counted(&payload)].concat(),
            )
        };
        if !strict {
            assert_eq!(b.host_step_bytes(&lookup(7, b"{}")), 1);
            assert_eq!(b.output(), envelope(107, &[]));
            assert_eq!(b.host_step_bytes(&plan), 1);
        }
        let result = hydration_frame(&owner, 2, false, &[]);
        assert_eq!(b.host_step_bytes(&result), ERR_PROTOCOL);
        assert!(b.output().is_empty());
        let mut malformed = lookup(7, b"{}");
        *malformed.last_mut().unwrap() = b'!';
        for req in [malformed, lookup(8, b"{}"), lookup(7, b"[]")] {
            assert_eq!(b.host_step_bytes(&req), 1);
            assert_eq!(b.output(), envelope(107, &[]));
        }
        assert_eq!(b.host_step_bytes(&lookup(0, b"{}")), 1);
        assert_eq!(
            b.output(),
            envelope(104, &[0, 7, 0, 0, 0, 2, 0, 0, 0, b'{', b'}'])
        );
        assert_eq!(b.host_step_bytes(&lookup(7, b"{}")), 1);
        assert_eq!(b.output(), envelope(107, &[]));
        assert_eq!(b.host_step_bytes(&result), 1);
        assert_eq!(b.output(), envelope(104, &[0; 28]));
        assert_eq!(b.host_step_bytes(&result), ERR_PROTOCOL);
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

#[test]
fn staged_query_replay_uses_registered_actor_grants_and_exact_delivery_bytes() {
    use fetch_boundary_checked::effect_plan::{Grant, Policy};
    use fetch_broker_wasm::{
        hydration::{GrantOpBinding, InitReplayOpsInput, encode_init_replay_ops},
        wire,
    };
    let grant = Grant {
        actor: 1,
        capability: 1,
        binding: 1,
        export: 1,
        plan: 0,
        kind: 0,
    };
    let other = Grant { actor: 2, ..grant };
    for (registered, approved, expected) in [
        (true, true, true),
        (false, true, false),
        (true, false, false),
    ] {
        let policy = Policy {
            declared: vec![other, grant],
            approved: if approved {
                vec![grant, other]
            } else {
                vec![other]
            },
        };
        let mut b = Broker::new();
        assert_eq!(
            b.init_bytes(&wire::encode_init(1, 1, 10000, &policy, &[])),
            0
        );
        let names = InitReplayOpsInput {
            bindings: vec![
                GrantOpBinding {
                    grant: other,
                    op_name: "read".into(),
                },
                GrantOpBinding {
                    grant,
                    op_name: if registered { "read" } else { "another" }.into(),
                },
            ],
        };
        assert_eq!(b.init_replay_ops_bytes(&encode_init_replay_ops(&names)), 1);
        let mut request = bind();
        request[20] = 130;
        assert_eq!(b.host_step_bytes(&request), 1);
        let owner = b.output()[16..36].to_vec();
        assert_eq!(b.hydration_begin(1), 1);
        let mut effect = vec![1, 9, 0, 0, 0, 0, 0, 0, 0, 0];
        let plan = replay_plan(&owner, &[0, 0, 0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(b.host_step_bytes(&plan), 1);
        effect.extend(counted(b"read"));
        effect.extend(counted(b"{}"));
        assert_eq!(
            b.host_step_bytes(&hydration_frame(&owner, 2, false, &effect)),
            1
        );
        let mut entry = 9u32.to_le_bytes().to_vec();
        for part in [
            b"read".as_slice(),
            b"{}",
            b"tagged",
            b"found",
            br#"{"n":1}"#,
        ] {
            entry.extend(counted(part));
        }
        let observed = envelope(
            4,
            &[&[12][..], &owner, &1u64.to_le_bytes(), &counted(&entry)].concat(),
        );
        assert_eq!(b.host_step_bytes(&observed), 1);
        if expected {
            let mut response = vec![1, 9, 0, 0, 0];
            response.extend(counted(b"found"));
            response.extend(counted(br#"{"n":1}"#));
            assert_eq!(b.output(), envelope(104, &response));
        } else {
            assert_eq!(b.output(), envelope(107, &[]));
        }
    }
}

#[test]
fn store_replay_admits_the_complete_planned_batch_or_consumes_nothing() {
    let (mut b, _) = relay_session();
    let owner = b.output()[16..36].to_vec();
    assert_eq!(b.hydration_begin(2), 1);
    let plan = envelope(
        2,
        &[
            &owner[..],
            &1u64.to_le_bytes(),
            &[3, 0],
            &counted(&[2, 0, 0, 0, 1, 5, 0, 0, 0, 1, 5, 0, 0, 0, 0, 0, 0, 0]),
        ]
        .concat(),
    );
    assert_eq!(b.host_step_bytes(&plan), 1);
    assert_eq!(b.output(), envelope(104, &[1, 0, 0, 0, 2, 0, 0, 0]));
    let observe = |name: &str, seq: u32, value: &str, tail: &[u8]| {
        let mut rows = 2u32.to_le_bytes().to_vec();
        for (store, number, json) in [("store", 1u32, "true"), (name, seq, value)] {
            rows.extend(counted(store.as_bytes()));
            rows.extend(counted(b"field"));
            rows.extend(number.to_le_bytes());
            rows.extend(counted(json.as_bytes()));
        }
        rows.extend(tail);
        envelope(
            4,
            &[&[21][..], &owner, &1u64.to_le_bytes(), &counted(&rows)].concat(),
        )
    };
    let result = hydration_frame(&owner, 2, false, &[]);
    assert_eq!(b.host_step_bytes(&result), ERR_PROTOCOL);
    for request in [
        observe("store", 1, "true", &[]),
        observe("other", 2, "true", &[]),
        observe("store", 2, "{", &[]),
        observe("store", 2, "true", &[0]),
    ] {
        assert_eq!(b.host_step_bytes(&request), 1);
        assert_eq!(b.output(), envelope(107, &[]));
    }
    let approved = observe("store", 2, "false", &[]);
    assert_eq!(b.host_step_bytes(&approved), 1);
    assert_eq!(b.output(), envelope(104, &[]));
    assert_eq!(b.host_step_bytes(&approved), 1);
    assert_eq!(b.output(), envelope(107, &[]));
    assert_eq!(b.host_step_bytes(&result), 1);
    assert_eq!(b.host_step_bytes(&result), ERR_PROTOCOL);
    assert_eq!(b.admit_replay_entry_bytes(0, &[]), ERR_PROTOCOL);
}

fn network_session(driver: u8) -> Broker {
    network_with_limits(driver, [0; 5])
}

fn network_with_limits(driver: u8, limits: [u32; 5]) -> Broker {
    // Mutation, slot 7. One typed success, one refusal, one indeterminate outcome.
    let mut table = vec![1, 3, 0, 0, 0];
    for (status, verdict, tag, variant, code) in [
        (200u32, 0, 0, "saved", ""),
        (403, 1, 1, "", "denied"),
        (502, 2, 1, "", "offline"),
    ] {
        table.extend(status.to_le_bytes());
        table.extend([0; 9]);
        table.extend([verdict, tag, u8::from(!variant.is_empty())]);
        table.extend(counted(variant.as_bytes()));
        table.extend(counted(code.as_bytes()));
    }
    session_with_limits(driver, 1, &table, limits)
}

fn session_with_table(driver: u8, kind: u8, table: &[u8]) -> Broker {
    session_with_limits(driver, kind, table, [0; 5])
}

fn session_with_limits(driver: u8, kind: u8, table: &[u8], limits: [u32; 5]) -> Broker {
    let mut net = vec![1, 0, 0, 0, 7, 0, 0, 0];
    net.extend(counted(table));
    net.extend(1u32.to_le_bytes());
    net.extend(counted(b"save"));
    net.extend([7, 0, 0, 0, kind, driver]);
    net.extend(limits.into_iter().flat_map(u32::to_le_bytes));
    let (mut b, owner) = registered_session(Some(&net));
    let mut effect = vec![1, 42, 0, 0, 0, 1, 0, 0, 0, kind];
    effect.extend(counted(b"save"));
    effect.extend(counted(b"{}"));
    commit_frame(&mut b, &owner, 1, &[effect]);
    assert_eq!(&b.output()[65..75], &[1, 0, 0, 0, 4, 0, 24, 0, 0, 0]);
    b
}

fn operation(tag: u8, seq: u64, data: &[u8]) -> Vec<u8> {
    let mut body = vec![tag, 1, 0, 0, 0];
    body.extend(seq.to_le_bytes());
    body.extend(data);
    envelope(4, &body)
}

fn receipt(seq: u64, attempt: u32, status: u32, completion: Option<(u8, &str)>) -> Vec<u8> {
    let mut data = attempt.to_le_bytes().to_vec();
    data.extend([0; 4]);
    data.extend(status.to_le_bytes());
    data.extend([0; 9]);
    let (tag, value) = completion.unwrap_or((0, ""));
    data.extend([u8::from(completion.is_some()), tag]);
    data.extend(counted(value.as_bytes()));
    data.extend([1, 1, 0, 0]);
    operation(11, seq, &data)
}

fn completion(seq: u64, attempt: u32, tag: u8, variant: &str) -> Vec<u8> {
    let mut data = attempt.to_le_bytes().to_vec();
    data.push(tag);
    data.extend(counted(variant.as_bytes()));
    operation(19, seq, &data)
}

fn buffered(seq: u64, attempt: u32, allowance: u32, len: u32) -> Vec<u8> {
    let mut data = vec![7, 12, 0, 0, 0];
    for n in [attempt, allowance, len] {
        data.extend(n.to_le_bytes());
    }
    operation(10, seq, &data)
}

fn decoder_step(seq: u64, phase: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = vec![phase];
    body.extend(counted(payload));
    operation(10, seq, &body)
}

#[test]
fn confined_single_result_requires_the_joined_length_and_complete_decoder() {
    let mut b = network_with_limits(1, [9, 3, 2, 3, 1]);
    let size = 5u32.to_le_bytes();
    assert_eq!(b.host_step_bytes(&decoder_step(1, 2, &size)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
    assert_eq!(b.host_step_bytes(&buffered(2, 1, 5, 3)), 1);
    assert_eq!(b.host_step_bytes(&buffered(3, 1, 5, 2)), 1);
    assert_eq!(
        b.host_step_bytes(&decoder_step(4, 2, &[4, 0, 0, 0])),
        ERR_PROTOCOL
    );
    assert_eq!(b.host_step_bytes(&decoder_step(4, 2, &size)), 1);
    assert_eq!(b.output(), envelope(104, &[0, 2, 0, 0, 0]));
    assert_eq!(b.host_step_bytes(&decoder_step(5, 2, &size)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&buffered(5, 1, 5, 0)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&decoder_step(5, 4, &[])), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&decoder_step(5, 5, &[0])), ERR_PROTOCOL);
    for (seq, phase, value) in [(5, 5, 1), (6, 3, 2), (7, 3, 1), (8, 6, 0)] {
        assert_eq!(b.host_step_bytes(&decoder_step(seq, phase, &[])), 1);
        assert_eq!(b.output(), envelope(104, &[0, value, 0, 0, 0]));
    }
    assert_eq!(b.host_step_bytes(&decoder_step(9, 5, &[])), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&decoder_step(9, 2, &size)), ERR_PROTOCOL);
    assert_eq!(
        b.host_step_bytes(&receipt(9, 1, 200, Some((0, "saved")))),
        1
    );
    assert_eq!(b.host_step_bytes(&operation(3, 10, &[])), 1);
    assert_eq!(b.host_step_bytes(&operation(3, 11, &[])), 1);
    assert_eq!(b.output(), envelope(106, &[]));
}

#[test]
fn confined_single_result_blocks_partial_and_ambiguous_values() {
    // A decoder can emit several items while flushing empty input.
    for (total, max, items, stop, count) in [
        (0u32, 0, 0, 8, 0),
        (0, 0, 2, 8, 2),
        (0, 1, 2, 4, 0),
        (3, 0, 1, 7, 0),
    ] {
        let mut b = network_with_limits(1, [9, 4, 2, 3, max]);
        assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
        let mut seq = 2;
        if total != 0 {
            assert_eq!(b.host_step_bytes(&buffered(seq, 1, 9, total)), 1);
            seq += 1;
        }
        assert_eq!(
            b.host_step_bytes(&decoder_step(seq, 2, &total.to_le_bytes())),
            1
        );
        seq += 1;
        for i in 1..=items {
            assert_eq!(b.host_step_bytes(&decoder_step(seq, 5, &[])), 1);
            seq += 1;
            if stop != 4 || i != items {
                assert_eq!(b.output(), envelope(104, &[0, i, 0, 0, 0]));
            }
        }
        if stop != 4 {
            assert_eq!(b.host_step_bytes(&decoder_step(seq, 6, &[])), 1);
            seq += 1;
        }
        assert_eq!(b.output(), envelope(104, &[stop, count, 0, 0, 0]));
        assert_eq!(b.host_step_bytes(&decoder_step(seq, 6, &[])), ERR_PROTOCOL);
        assert_eq!(
            b.host_step_bytes(&receipt(seq, 1, 200, Some((0, "saved")))),
            ERR_PROTOCOL
        );
        assert_eq!(b.host_step_bytes(&operation(3, seq, &[])), ERR_PROTOCOL);
        assert_eq!(b.host_step_bytes(&operation(4, seq, &[])), 1);
        assert_eq!(b.output().last(), Some(&1));
    }
}

#[test]
fn buffered_reads_follow_their_attempt_across_interleaved_trusted_responses() {
    let mut b = network_with_limits(2, [9, 5, 2, 3, 0]);
    assert_eq!(b.host_step_bytes(&buffered(1, 1, 5, 1)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
    assert_eq!(b.host_step_bytes(&operation(7, 2, &[])), 1);
    for len in [0, 11, 13] {
        let mut data = vec![7];
        data.extend(counted(&vec![0; len]));
        assert_eq!(b.host_step_bytes(&operation(10, 3, &data)), ERR_PROTOCOL);
    }
    assert_eq!(b.host_step_bytes(&buffered(3, 3, 5, 1)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&buffered(3, 2, 5, 3)), 1);
    assert_eq!(b.output(), envelope(104, &[0, 3, 0, 0, 0]));
    assert_eq!(b.host_step_bytes(&buffered(3, 2, 5, 3)), 1);
    assert_eq!(b.output(), envelope(106, &[]));
    assert_eq!(b.host_step_bytes(&buffered(4, 1, 4, 4)), 1);
    assert_eq!(b.output(), envelope(104, &[0, 4, 0, 0, 0]));
    assert_eq!(b.host_step_bytes(&buffered(5, 2, 6, 2)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&buffered(5, 2, 5, 2)), 1);
    assert_eq!(b.output(), envelope(104, &[0, 5, 0, 0, 0]));
    assert_eq!(b.host_step_bytes(&receipt(6, 2, 403, None)), 1);
    assert_eq!(b.host_step_bytes(&buffered(7, 2, 5, 0)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&buffered(7, 1, 4, 0)), 1);
    assert_eq!(b.output(), envelope(104, &[0, 4, 0, 0, 0]));
    assert_eq!(b.host_step_bytes(&operation(4, 8, &[])), 1);
    assert_eq!(b.host_step_bytes(&buffered(9, 1, 4, 0)), 1);
    assert_eq!(b.output(), envelope(106, &[]));
}

#[test]
fn buffered_budget_failure_stops_the_attempt_without_acknowledging_a_mutation() {
    for driver in [0, 1, 2] {
        for (limits, allowance, first, second, reason) in [
            ([8, 0, 0, 0, 0], 6, 3, 4, 1),
            ([5, 0, 0, 0, 0], 7, 3, 3, 1),
            ([0, 3, 0, 0, 0], 8, 1, 4, 2),
            ([0, 5, 2, 3, 0], 8, 0, 5, 3),
            ([0, 0, 0, 0, 0], u32::MAX, u32::MAX, 1, 1),
            ([0, 0, 1, 0, 0], u32::MAX, u32::MAX, 0, 3),
        ] {
            let mut b = network_with_limits(driver, limits);
            assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
            assert_eq!(b.host_step_bytes(&buffered(2, 1, allowance, first)), 1);
            assert_eq!(b.output()[12], 0);
            assert_eq!(b.host_step_bytes(&buffered(3, 1, allowance, second)), 1);
            assert_eq!(b.output(), envelope(104, &[reason, 0, 0, 0, 0]));
            assert_eq!(
                b.host_step_bytes(&buffered(4, 1, allowance, 0)),
                ERR_PROTOCOL
            );
            assert_eq!(b.host_step_bytes(&receipt(4, 1, 403, None)), ERR_PROTOCOL);
            assert_eq!(b.host_step_bytes(&operation(3, 4, &[])), ERR_PROTOCOL);
            assert_eq!(b.host_step_bytes(&operation(4, 4, &[])), 1);
            assert_eq!(b.output().last(), Some(&1));
        }
    }
}

#[test]
fn direct_wire_matches_headers_once_and_publishes_only_after_body_admission() {
    // Two independent Wire v2 rows. 200 => Applied(JSON), 409 => Refused(empty).
    let table = [3, 2, 0, 0, 0, 200, 0, 0, 0, 1, 1, 153, 1, 0, 0, 0, 0];
    let status =
        |seq, code: u32| operation(11, seq, &[1u32.to_le_bytes(), code.to_le_bytes()].concat());
    for (code, empty, expected) in [(200, 0, [1, 1]), (409, 1, [2, 0])] {
        let mut b = session_with_table(0, 1, &table);
        assert_eq!(b.host_step_bytes(&status(1, code)), ERR_PROTOCOL);
        assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
        assert_eq!(b.host_step_bytes(&buffered(2, 1, 64, 1)), ERR_PROTOCOL);
        assert_eq!(
            b.host_step_bytes(&operation(8, 2, &1u32.to_le_bytes())),
            ERR_PROTOCOL
        );
        assert_eq!(b.host_step_bytes(&completion(2, 1, 1, "")), ERR_PROTOCOL);
        assert_eq!(b.host_step_bytes(&status(2, code)), 1);
        assert_eq!(b.output(), envelope(104, &[1]));
        assert_eq!(b.host_step_bytes(&status(3, code)), ERR_PROTOCOL);
        assert_eq!(b.host_step_bytes(&operation(3, 3, &[])), ERR_PROTOCOL);
        assert_eq!(b.host_step_bytes(&buffered(3, 1, 64, 2)), 1);
        for invalid in [
            completion(4, 2, empty, ""),
            completion(4, 1, 2, ""),
            completion(4, 1, empty, "x"),
        ] {
            assert_eq!(b.host_step_bytes(&invalid), ERR_PROTOCOL);
        }
        assert_eq!(b.host_step_bytes(&completion(4, 1, empty, "")), 1);
        assert_eq!(b.output(), envelope(104, &expected));
        assert_eq!(b.host_step_bytes(&buffered(5, 1, 64, 1)), ERR_PROTOCOL);
        assert_eq!(
            b.host_step_bytes(&completion(5, 1, empty, "")),
            ERR_PROTOCOL
        );
        assert_eq!(b.host_step_bytes(&operation(3, 5, &[])), 1);
        assert_eq!(b.host_step_bytes(&operation(3, 6, &[])), 1);
        assert_eq!(b.output(), envelope(106, &[]));
    }
}

#[test]
fn wire_unmatched_or_applied_remain_ambiguous_but_a_registered_refusal_survives_bad_body() {
    let table = [3, 2, 0, 0, 0, 200, 0, 0, 0, 1, 0, 153, 1, 0, 0, 0, 0];
    for (code, matched, unknown) in [(200u32, true, 1), (409, true, 0), (403, false, 1)] {
        let mut b = session_with_table(0, 1, &table);
        assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
        let data = [1u32.to_le_bytes(), code.to_le_bytes()].concat();
        assert_eq!(b.host_step_bytes(&operation(11, 2, &data)), 1);
        assert_eq!(b.output(), envelope(104, &[u8::from(matched)]));
        let seq = if matched {
            assert_eq!(b.host_step_bytes(&completion(3, 1, 0, "")), 1);
            assert_eq!(b.output(), envelope(104, &[0]));
            4
        } else {
            3
        };
        assert_eq!(b.host_step_bytes(&operation(3, seq, &[])), ERR_PROTOCOL);
        assert_eq!(b.host_step_bytes(&operation(4, seq, &[])), 1);
        assert_eq!(b.output().last(), Some(&unknown));
    }
}

#[test]
fn dispatched_mutation_accepts_exactly_one_neutral_receipt() {
    let mut b = network_session(0);
    assert_eq!(b.host_step_bytes(&receipt(1, 1, 403, None)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
    assert_eq!(b.host_step_bytes(&operation(3, 2, &[])), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&receipt(2, 2, 403, None)), ERR_PROTOCOL);
    assert_eq!(b.host_step_bytes(&receipt(2, 1, 403, None)), 1);
    let mut expected = vec![1, 1, 1, 0, 0, 0];
    expected.extend(counted(b"denied"));
    assert_eq!(b.output(), envelope(104, &expected));
    assert_eq!(b.host_step_bytes(&receipt(2, 1, 403, None)), 1);
    assert_eq!(b.output(), envelope(106, &[]));
    assert_eq!(b.host_step_bytes(&receipt(3, 1, 403, None)), ERR_PROTOCOL);
    assert_eq!(
        b.host_step_bytes(&operation(8, 3, &1u32.to_le_bytes())),
        ERR_PROTOCOL
    );
    assert_eq!(b.host_step_bytes(&operation(4, 3, &[])), 1);
    assert_eq!(b.output().last(), Some(&0));
}

#[test]
fn capabilities_cannot_substitute_completion_or_forge_refusal() {
    for (status, tag, value, action, ambiguous) in [
        (403, 1, "denied", 1, 0),
        (403, 1, "other", 3, 1),
        (502, 1, "offline", 4, 1),
        (200, 0, "other", 3, 1),
        (599, 0, "saved", 3, 1),
    ] {
        let mut b = network_session(1);
        assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
        assert_eq!(
            b.host_step_bytes(&receipt(2, 1, status, Some((tag, value)))),
            1
        );
        assert_eq!(b.output()[12], action);
        assert_eq!(b.host_step_bytes(&operation(3, 3, &[])), ERR_PROTOCOL);
        assert_eq!(b.host_step_bytes(&operation(4, 3, &[])), 1);
        assert_eq!(b.output().last(), Some(&ambiguous));
    }
    for driver in [0, 2] {
        for (variant, accepted) in [("saved", true), ("other", false)] {
            let mut b = network_session(driver);
            assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
            assert_eq!(b.host_step_bytes(&receipt(2, 1, 200, None)), 1);
            assert_eq!(b.host_step_bytes(&operation(3, 3, &[])), ERR_PROTOCOL);
            assert_eq!(
                b.host_step_bytes(&completion(3, 2, 0, variant)),
                ERR_PROTOCOL
            );
            assert_eq!(b.host_step_bytes(&completion(3, 1, 0, variant)), 1);
            assert_eq!(b.output(), envelope(104, &[u8::from(accepted)]));
            assert_eq!(
                b.host_step_bytes(&completion(4, 1, 0, variant)),
                ERR_PROTOCOL
            );
            assert_eq!(
                b.host_step_bytes(&operation(3, 4, &[])),
                if accepted { 1 } else { ERR_PROTOCOL }
            );
        }
    }
}

#[test]
fn trusted_refusal_requires_the_matching_provider_result() {
    // HTTP NotApplied alone cannot authenticate a provider's result.
    for result in [
        None,
        Some((1, "denied")),
        Some((1, "other")),
        Some((0, "saved")),
    ] {
        let mut b = network_session(2);
        assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
        assert_eq!(b.host_step_bytes(&receipt(2, 1, 403, None)), 1);
        let matched = result == Some((1, "denied"));
        let seq = if let Some((tag, code)) = result {
            assert_eq!(b.host_step_bytes(&completion(3, 1, tag, code)), 1);
            assert_eq!(b.output(), envelope(104, &[u8::from(matched)]));
            assert_eq!(
                b.host_step_bytes(&completion(4, 1, 1, "denied")),
                ERR_PROTOCOL
            );
            4
        } else {
            3
        };
        assert_eq!(b.host_step_bytes(&operation(4, seq, &[])), 1);
        assert_eq!(b.output().last(), Some(&u8::from(!matched)), "{result:?}");
        assert_eq!(b.host_step_bytes(&operation(4, seq + 1, &[])), 1);
        assert_eq!(b.output(), envelope(106, &[]));
    }
}

#[test]
fn mismatched_completion_cannot_be_replaced_by_another_response() {
    let mut b = network_session(2);
    for seq in [1, 2] {
        assert_eq!(b.host_step_bytes(&operation(7, seq, &[])), 1);
    }
    assert_eq!(b.host_step_bytes(&receipt(3, 2, 403, None)), 1);
    assert_eq!(b.host_step_bytes(&completion(4, 2, 1, "wrong")), 1);
    assert_eq!(b.output(), envelope(104, &[0]));
    for late in [
        receipt(5, 1, 403, None),
        operation(7, 5, &[]),
        operation(3, 5, &[]),
    ] {
        assert_eq!(b.host_step_bytes(&late), ERR_PROTOCOL);
        assert!(b.output().is_empty());
    }
    assert_eq!(b.host_step_bytes(&operation(4, 5, &[])), 1);
    assert_eq!(b.output().last(), Some(&1));
}

#[test]
fn later_receipt_does_not_clear_an_unrelated_attempt() {
    let mut b = network_session(2);
    for seq in [1, 2] {
        assert_eq!(b.host_step_bytes(&operation(7, seq, &[])), 1);
    }
    assert_eq!(b.host_step_bytes(&receipt(3, 2, 403, None)), 1);
    assert_eq!(b.host_step_bytes(&completion(4, 2, 1, "denied")), 1);
    assert_eq!(b.output(), envelope(104, &[1]));
    assert_eq!(b.host_step_bytes(&operation(4, 5, &[])), 1);
    assert_eq!(b.output().last(), Some(&1));
}

#[test]
fn stream_start_binds_registered_headers_before_reader_or_delivery() {
    let mut table = vec![2, 1, 0, 0, 0, 200, 0, 0, 0];
    table.extend([0; 5]);
    table.extend(1u32.to_le_bytes());
    table.extend(counted(b"x-test"));
    table.extend(counted(b"local"));
    table.extend([0, 2, 0]);
    table.extend([0; 8]);
    for driver in [0, 1] {
        for approved in [true, false] {
            let mut b = session_with_table(driver, 2, &table);
            assert_eq!(b.host_step_bytes(&operation(7, 1, &[])), 1);
            let body = |seq| {
                if driver == 0 {
                    operation(10, seq, &[0; 5])
                } else {
                    // Confined packet with a four-byte length observation.
                    operation(10, seq, &[2, 4, 0, 0, 0, 1, 0, 0, 0])
                }
            };
            assert_eq!(b.host_step_bytes(&body(2)), ERR_PROTOCOL);
            assert_eq!(b.host_step_bytes(&operation(3, 2, &[])), ERR_PROTOCOL);
            let mut start = vec![1, 0, 0, 0, 200, 0, 0, 0, 1, 0, 0, 0];
            start.extend(counted(b"X-Test"));
            start.extend(counted(if approved { b" local " } else { b"wrong" }));
            assert_eq!(b.host_step_bytes(&operation(20, 2, &start)), 1);
            let bit = u8::from(approved);
            assert_eq!(b.output(), envelope(104, &[bit, bit, 0, 0, 0]));
            assert_eq!(b.host_step_bytes(&operation(20, 3, &start)), ERR_PROTOCOL);
            // Header approval alone does not authorize an actor item.
            assert_eq!(b.host_step_bytes(&operation(3, 3, &[])), ERR_PROTOCOL);
            assert_eq!(
                b.host_step_bytes(&body(3)),
                if approved { 1 } else { ERR_PROTOCOL }
            );
            if driver == 1 && approved {
                assert_eq!(b.output(), envelope(104, &[0, 1, 0, 0, 0]));
                assert_eq!(b.host_step_bytes(&operation(3, 4, &[])), ERR_PROTOCOL);
                assert_eq!(b.host_step_bytes(&operation(10, 4, &[5, 0, 0, 0, 0])), 1);
                assert_eq!(b.output(), envelope(104, &[0; 5]));
                assert_eq!(b.host_step_bytes(&operation(3, 5, &[])), 1);
            }
        }
    }
}
