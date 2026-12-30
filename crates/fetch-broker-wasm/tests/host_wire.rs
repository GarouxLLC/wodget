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
    let fire = envelope(4, &[1, 1, 0, 0, 0]);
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
    let mut trailing = fire.clone();
    trailing.push(0);
    trailing[8] += 1;
    assert!(broker.host_step_bytes(&trailing) < 0);
    assert_eq!(broker.host_step_bytes(&fire), 1);
    assert_eq!(&broker.output()[12..32], owner);
    assert_eq!(&broker.output()[32..], &[42, 0, 0, 0]);
    assert_eq!(broker.host_step_bytes(&fire), 1);
    assert_eq!(broker.output(), envelope(106, &[]));
    assert_eq!(broker.host_step_bytes(&counts), 1);
    assert_eq!(broker.output(), envelope(104, &[0; 4]));
}

#[test]
fn unsupported_intent_fails_before_application() {
    let mut b = bound();
    assert_eq!(b.host_step_bytes(&prepare(&[2, 42, 0, 0, 0])), 1);
    assert_eq!(b.output()[6], 105);
    assert_eq!(b.dom_state().unwrap().node_count(), 0);
    assert!(!b.dom_state().unwrap().is_actor_live(0));
}
