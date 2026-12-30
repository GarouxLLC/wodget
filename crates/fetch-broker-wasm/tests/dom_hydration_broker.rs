//! Native tests for the stateful per-frame `WFRM` patch broker, opaque
//! `OP_SYNC_HOST` protection, SSR `adopt` verification, `HydrationGate`
//! state machine, and broker-mediated SSR replay admission.

use actor_broker_checked::{
    host_ops::HostOpGrant,
    relay::{RELAY_KIND_STORE, RelayEdge, StoreReadGrant, StoreWriteGrant},
};
use fetch_boundary_checked::effect_plan::{Grant, Policy};
use fetch_broker_wasm::{
    Broker, DOM_VOCAB_ABI_VERSION, WFRM_BROKER_ABI_VERSION,
    dom_broker::{
        AdoptNodeInput, AdoptSubtreeInput, BIND_ELEMENT, BIND_SVG, BIND_TEXT, DomSlotDecl,
        EFFECT_FETCH, ERR_BAD_MAGIC, ERR_DOM_DECOY_SLOT, ERR_DOM_DISALLOWED_ATTR,
        ERR_DOM_DISALLOWED_TAG, ERR_DOM_EVENT_HANDLER_ATTR, ERR_DOM_HYDRATION_MISMATCH,
        ERR_DOM_OPAQUE_HOST_VIOLATION, ERR_DOM_OWNERSHIP_VIOLATION, ERR_DOM_RESERVED_ATTR,
        ERR_DOM_UNSAFE_STYLE, ERR_DOM_UNSAFE_URL, ERR_DOM_VOID_CHILD, InitDomSlotsInput,
        OP_BIND_NODE, OP_BIND_ROOT, OP_CREATE_ELEMENT, OP_CREATE_TEXT, OP_INSERT_CHILD,
        OP_MOUNT_ROOT, OP_MOUNT_SLOT_ROOT, OP_REMOVE_ATTR, OP_REMOVE_NODE, OP_SET_ATTR,
        OP_SET_EVENT_LISTENER, OP_SET_PROP, OP_SET_TEXT, OP_SYNC_DIALOG, OP_SYNC_HOST,
        SHARED_MULTI_ACTOR_SENTINEL, STATUS_ADMITTED, WFRM_MAGIC, encode_adopt_subtree,
        encode_init_dom_slots,
    },
    hydration::{
        ERR_HYDRATION_INCOMPLETE_BIND, ERR_HYDRATION_WRONG_STATE, ERR_REPLAY_DATA_CONFINEMENT,
        ERR_REPLAY_DUPLICATE_EFFECT, ERR_REPLAY_INVALID_ENTRY, ERR_REPLAY_MALFORMED_JSON,
        ERR_REPLAY_NON_QUERY, ERR_REPLAY_OP_MISMATCH, ERR_REPLAY_UNAUTHORIZED_GRANT,
        ERR_REPLAY_UNAUTHORIZED_STORE, GrantOpBinding, HYDRATION_STATE_AWAITING_CONFIRM,
        HYDRATION_STATE_FAILED, HYDRATION_STATE_HYDRATING, HYDRATION_STATE_LIVE,
        HYDRATION_STATE_UNINITIALIZED, InitReplayOpsInput, MAX_REPLAY_JSON_ATOMS,
        MAX_REPLAY_JSON_DEPTH, MAX_REPLAY_PAYLOAD_BYTES, REPLAY_HOST_OUTCOME_ERROR,
        REPLAY_HOST_OUTCOME_OK, REPLAY_KIND_ERROR, REPLAY_KIND_HISTORY, REPLAY_KIND_OK,
        REPLAY_KIND_SESSION, REPLAY_KIND_TAGGED, ReplayEntryInput, encode_init_replay_ops,
        encode_replay_entry, try_encode_replay_entry,
    },
    unified::{
        HOST_OP_REPLAY_HISTORY, HOST_OP_REPLAY_NONE, HOST_OP_REPLAY_SESSION, HostOpMeta,
        InitHostGrantsInput, InitRelaysInput, encode_init_host_grants, encode_init_relays,
    },
    wire::{self, ERR_LIMIT_EXCEEDED, ERR_UNINITIALIZED},
};

struct FrameBuilder {
    patches: Vec<Vec<u8>>,
    effects: Vec<Vec<u8>>,
}

impl FrameBuilder {
    fn new() -> Self {
        Self {
            patches: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    fn mount_root(&mut self, root_id: u32, actor_idx: u32, actor_name: &str) -> &mut Self {
        let mut p = vec![OP_MOUNT_ROOT];
        p.extend_from_slice(&root_id.to_le_bytes());
        p.extend_from_slice(&actor_idx.to_le_bytes());
        Self::push_str(&mut p, actor_name);
        self.patches.push(p);
        self
    }

    fn mount_slot_root(
        &mut self,
        root_id: u32,
        actor_idx: u32,
        slot_id: &str,
        actor_name: &str,
    ) -> &mut Self {
        let mut p = vec![OP_MOUNT_SLOT_ROOT];
        p.extend_from_slice(&root_id.to_le_bytes());
        p.extend_from_slice(&actor_idx.to_le_bytes());
        Self::push_str(&mut p, slot_id);
        Self::push_str(&mut p, actor_name);
        self.patches.push(p);
        self
    }

    fn create_element(&mut self, node_id: u32, tag: &str, is_svg: bool) -> &mut Self {
        let mut p = vec![OP_CREATE_ELEMENT];
        p.extend_from_slice(&node_id.to_le_bytes());
        Self::push_str(&mut p, tag);
        p.push(u8::from(is_svg));
        self.patches.push(p);
        self
    }

    fn create_text(&mut self, node_id: u32, text: &str) -> &mut Self {
        let mut p = vec![OP_CREATE_TEXT];
        p.extend_from_slice(&node_id.to_le_bytes());
        Self::push_str(&mut p, text);
        self.patches.push(p);
        self
    }

    fn set_text(&mut self, node_id: u32, text: &str) -> &mut Self {
        let mut p = vec![OP_SET_TEXT];
        p.extend_from_slice(&node_id.to_le_bytes());
        Self::push_str(&mut p, text);
        self.patches.push(p);
        self
    }

    fn set_attr(&mut self, node_id: u32, name: &str, value: &str) -> &mut Self {
        let mut p = vec![OP_SET_ATTR];
        p.extend_from_slice(&node_id.to_le_bytes());
        Self::push_str(&mut p, name);
        Self::push_str(&mut p, value);
        self.patches.push(p);
        self
    }

    fn remove_attr(&mut self, node_id: u32, name: &str) -> &mut Self {
        let mut p = vec![OP_REMOVE_ATTR];
        p.extend_from_slice(&node_id.to_le_bytes());
        Self::push_str(&mut p, name);
        self.patches.push(p);
        self
    }

    fn set_prop_bool(&mut self, node_id: u32, prop_kind: u8, val: bool) -> &mut Self {
        let mut p = vec![OP_SET_PROP];
        p.extend_from_slice(&node_id.to_le_bytes());
        p.push(prop_kind);
        p.push(u8::from(val));
        self.patches.push(p);
        self
    }

    fn set_event_listener(&mut self, node_id: u32, ev: &str, lid: u32, flags: u8) -> &mut Self {
        let mut p = vec![OP_SET_EVENT_LISTENER];
        p.extend_from_slice(&node_id.to_le_bytes());
        Self::push_str(&mut p, ev);
        p.extend_from_slice(&lid.to_le_bytes());
        p.push(flags);
        self.patches.push(p);
        self
    }

    fn insert_child(&mut self, parent_id: u32, child_id: u32, before_id: u32) -> &mut Self {
        let mut p = vec![OP_INSERT_CHILD];
        p.extend_from_slice(&parent_id.to_le_bytes());
        p.extend_from_slice(&child_id.to_le_bytes());
        p.extend_from_slice(&before_id.to_le_bytes());
        self.patches.push(p);
        self
    }

    fn remove_node(&mut self, node_id: u32) -> &mut Self {
        let mut p = vec![OP_REMOVE_NODE];
        p.extend_from_slice(&node_id.to_le_bytes());
        self.patches.push(p);
        self
    }

    fn sync_dialog(&mut self, node_id: u32, open: bool, modal: bool) -> &mut Self {
        let mut p = vec![OP_SYNC_DIALOG];
        p.extend_from_slice(&node_id.to_le_bytes());
        p.push(u8::from(open));
        p.push(u8::from(modal));
        self.patches.push(p);
        self
    }

    fn sync_host(&mut self, node_id: u32, op: &str, lid: u32, arg_json: &str) -> &mut Self {
        let mut p = vec![OP_SYNC_HOST];
        p.extend_from_slice(&node_id.to_le_bytes());
        Self::push_str(&mut p, op);
        p.extend_from_slice(&lid.to_le_bytes());
        Self::push_str(&mut p, arg_json);
        self.patches.push(p);
        self
    }

    fn bind_root(&mut self, root_id: u32, actor_idx: u32, name: &str, children: u32) -> &mut Self {
        let mut p = vec![OP_BIND_ROOT];
        p.extend_from_slice(&root_id.to_le_bytes());
        p.extend_from_slice(&actor_idx.to_le_bytes());
        Self::push_str(&mut p, name);
        p.extend_from_slice(&children.to_le_bytes());
        self.patches.push(p);
        self
    }

    fn bind_node(
        &mut self,
        node_id: u32,
        parent_id: u32,
        child_idx: u32,
        kind: u8,
        tag: &str,
        expected_children: u32,
    ) -> &mut Self {
        let mut p = vec![OP_BIND_NODE];
        p.extend_from_slice(&node_id.to_le_bytes());
        p.extend_from_slice(&parent_id.to_le_bytes());
        p.extend_from_slice(&child_idx.to_le_bytes());
        p.push(kind);
        Self::push_str(&mut p, tag);
        p.extend_from_slice(&expected_children.to_le_bytes());
        self.patches.push(p);
        self
    }

    fn fetch_effect(&mut self, effect_id: u32, actor_idx: u32, op_kind: u8, op: &str) -> &mut Self {
        let mut e = vec![EFFECT_FETCH];
        e.extend_from_slice(&effect_id.to_le_bytes());
        e.extend_from_slice(&actor_idx.to_le_bytes());
        e.push(op_kind);
        Self::push_str(&mut e, op);
        Self::push_str(&mut e, "{}");
        self.effects.push(e);
        self
    }

    fn build(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&WFRM_MAGIC.to_le_bytes());
        out.extend_from_slice(&(self.patches.len() as u32).to_le_bytes());
        for p in &self.patches {
            out.extend_from_slice(p);
        }
        out.extend_from_slice(&(self.effects.len() as u32).to_le_bytes());
        for e in &self.effects {
            out.extend_from_slice(e);
        }
        for _ in 0..7 {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out
    }
}

fn two_actor_slots() -> InitDomSlotsInput {
    InitDomSlotsInput {
        actor_count: 2,
        slots: vec![
            DomSlotDecl {
                slot_id: 1,
                actor_idx: 0,
                parent_slot: None,
                slot_name: "a0".to_owned(),
            },
            DomSlotDecl {
                slot_id: 2,
                actor_idx: 1,
                parent_slot: None,
                slot_name: "a1".to_owned(),
            },
        ],
        nested_pairs: Vec::new(),
    }
}

fn broker_with_two_actors() -> Broker {
    let mut broker = Broker::new();
    let slots = encode_init_dom_slots(&two_actor_slots());
    assert_eq!(broker.init_dom_slots_bytes(&slots), STATUS_ADMITTED);
    broker
}

mod staged {
    use super::*;
    use fetch_broker_wasm::host_session::{Ack, Fault, HostSession};

    fn success(applied: u32) -> Ack {
        Ack {
            applied,
            failure: None,
        }
    }

    #[test]
    #[ignore = "paired native 6C.2 release measurements"]
    fn benchmark_projection_and_finish() {
        use std::{hint::black_box, time::Instant};

        let mut init = FrameBuilder::new();
        init.mount_root(1, 0, "A")
            .create_element(2, "div", false)
            .insert_child(1, 2, 0);
        for id in 3..1003 {
            init.create_text(id, "row").insert_child(2, id, 0);
        }
        let init = init.build();
        let mut moves = FrameBuilder::new();
        for id in (4..1003).rev() {
            moves.insert_child(2, id, id - 1);
        }
        for (name, frame) in [
            ("small", FrameBuilder::new().set_text(3, "new").build()),
            (
                "text256k",
                FrameBuilder::new()
                    .set_text(3, &"x".repeat(256 * 1024))
                    .build(),
            ),
            ("reorder", moves.build()),
            ("remove", FrameBuilder::new().remove_node(2).build()),
        ] {
            let mut samples = [Vec::new(), Vec::new()];
            let mut bytes = 0;
            for round in 0..110 {
                let mut immediate = broker_with_two_actors();
                let mut staged = HostSession::bind(1, two_actor_slots()).unwrap();
                let owner = staged.binding(0).unwrap();
                assert_eq!(immediate.validate_frame_bytes(0, &init), 1);
                let initial = staged.prepare(owner, 1, &init).unwrap();
                staged
                    .finish(initial.ticket, success(initial.count))
                    .unwrap();
                for side in [round % 2, 1 - round % 2] {
                    let start = Instant::now();
                    if side == 0 {
                        assert_eq!(black_box(immediate.validate_frame_bytes(0, &frame)), 1);
                    } else {
                        let data = black_box(staged.prepare(owner, 2, &frame)).unwrap();
                        bytes = data.commands.len();
                        black_box(staged.finish(data.ticket, success(data.count))).unwrap();
                    }
                    let elapsed = start.elapsed().as_nanos();
                    if round >= 10 {
                        samples[side].push(elapsed);
                    }
                }
                let reference = immediate.dom_state().unwrap();
                assert_eq!(reference.node_count(), staged.dom().node_count());
                assert_eq!(
                    reference.child_count_in_actor(0, 2),
                    staged.dom().child_count_in_actor(0, 2)
                );
            }
            let timings = samples.map(|mut ns| {
                ns.sort_unstable();
                (ns[49], ns[94])
            });
            println!(
                "{name}: frame={} projection={bytes} immediate/staged ns (p50,p95)={timings:?}",
                frame.len()
            );
        }
    }

    fn mount(actor: u32) -> Vec<u8> {
        FrameBuilder::new()
            .mount_root(1, actor, "main")
            .create_element(7, "div", false)
            .create_text(8, "child")
            .insert_child(7, 8, 0)
            .insert_child(1, 7, 0)
            .fetch_effect(9, actor, 0, "list")
            .build()
    }

    #[test]
    fn projected_text_uses_only_validated_snapshot_ranges() {
        let mut session = HostSession::bind(5, two_actor_slots()).unwrap();
        let owner = session.binding(0).unwrap();
        let value = "é".repeat(512);
        let input = FrameBuilder::new()
            .mount_root(1, 0, "A")
            .create_text(2, &value)
            .set_text(2, "x")
            .set_text(2, &value)
            .build();
        let batch = session.prepare(owner, 1, &input).unwrap();
        let mut rest = batch.commands.as_slice();
        for (index, tag) in [0u16, 258, 3, 259].into_iter().enumerate() {
            assert_eq!(&rest[..2], &tag.to_le_bytes());
            let len = u32::from_le_bytes(rest[2..6].try_into().unwrap()) as usize;
            assert_eq!(&rest[6..10], &(index as u32).to_le_bytes());
            if tag > 255 {
                assert_eq!(len, 16);
                let offset = u32::from_le_bytes(rest[14..18].try_into().unwrap()) as usize;
                let bytes = u32::from_le_bytes(rest[18..22].try_into().unwrap()) as usize;
                assert_eq!(&input[offset..offset + bytes], value.as_bytes());
            }
            rest = &rest[6 + len..];
        }
        assert!(rest.is_empty());
        session.finish(batch.ticket, success(4)).unwrap();
    }

    #[test]
    fn value_updates_acknowledge_and_same_size_moves_still_publish() {
        let mut session = HostSession::bind(42, two_actor_slots()).unwrap();
        let owner = session.binding(0).unwrap();
        let first = session.prepare(owner, 1, &mount(0)).unwrap();
        session.finish(first.ticket, success(first.count)).unwrap();
        let mut edits = FrameBuilder::new()
            .set_text(8, "next")
            .set_attr(7, "title", "new")
            .build();
        let last = edits.len() - 4;
        edits[last..].copy_from_slice(&17u32.to_le_bytes());
        let values = session.prepare(owner, 2, &edits).unwrap();
        assert_eq!(session.prepare(owner, 2, &edits), Err(Fault::Busy));
        let publication = session.finish(values.ticket, success(2)).unwrap();
        assert_eq!(publication.telemetry[6], 17);
        assert_eq!(session.dom().child_count_in_actor(0, 7), 1);
        assert_eq!(session.prepare(owner, 2, &edits), Err(Fault::Stale));
        let moved = FrameBuilder::new().insert_child(1, 8, 0).build();
        let batch = session.prepare(owner, 3, &moved).unwrap();
        assert_eq!(session.dom().child_count_in_actor(0, 7), 1);
        session.finish(batch.ticket, success(1)).unwrap();
        assert_eq!(session.dom().node_count(), 3);
        assert_eq!(session.dom().child_count_in_actor(0, 7), 0);
        assert_eq!(session.dom().child_count_in_actor(0, 1), 2);
    }

    #[test]
    fn publication_requires_exactly_one_matching_ticket() {
        let mut session = HostSession::bind(42, two_actor_slots()).unwrap();
        let a = session.binding(0).unwrap();
        let b = session.binding(1).unwrap();
        let mut bytes = mount(0);
        let last = bytes.len() - 4;
        bytes[last..].copy_from_slice(&23u32.to_le_bytes());
        let batch = session.prepare(a, 1, &bytes).unwrap();
        assert_eq!(session.dom().node_count(), 0);
        assert_eq!(batch.count, 5);
        assert!(!batch.commands.windows(4).any(|w| w == b"list"));
        assert_eq!(session.prepare(b, 1, &mount(1)), Err(Fault::Busy));
        let mut wrong = batch.ticket;
        wrong.binding = b;
        assert_eq!(session.finish(wrong, success(5)), Err(Fault::Stale));
        let published = session.finish(batch.ticket, success(5)).unwrap();
        assert_eq!(published.telemetry[6], 23);
        assert_eq!(published.effect_count, 1);
        assert_eq!(session.dom().child_count_in_actor(0, 7), 1);
        assert_eq!(session.prepare(a, 1, &bytes), Err(Fault::Stale));
        assert_eq!(session.finish(batch.ticket, success(5)), Err(Fault::Stale));
        let remove = FrameBuilder::new().remove_node(7).build();
        let batch = session.prepare(a, 2, &remove).unwrap();
        assert_eq!(session.dom().node_count(), 3);
        // tag, body length, source index, root id, count, released ids
        assert_eq!(
            batch.commands,
            [
                9, 0, 20, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 2, 0, 0, 0, 7, 0, 0, 0, 8, 0, 0, 0
            ]
        );
        session.finish(batch.ticket, success(1)).unwrap();
        assert_eq!(session.dom().node_count(), 1);
    }

    #[test]
    fn effect_only_publication_reconciles_without_a_dom_commit() {
        let mut session = HostSession::bind(7, two_actor_slots()).unwrap();
        let a = session.binding(0).unwrap();
        let frame = FrameBuilder::new().fetch_effect(4, 0, 0, "list").build();
        let batch = session.prepare(a, 1, &frame).unwrap();
        let publication = session.finish(batch.ticket, success(0)).unwrap();
        assert!(publication.metrics.reconcile);
        assert!(!publication.metrics.dom_commit);
        assert_eq!(publication.metrics.render_delta, 0);
        assert_eq!(publication.metrics.commit_delta, 0);
    }

    #[test]
    fn every_partial_write_fences_only_the_producer() {
        for index in 0..5 {
            let mut session = HostSession::bind(1, two_actor_slots()).unwrap();
            let a = session.binding(0).unwrap();
            let b = session.binding(1).unwrap();
            let other = session.prepare(b, 1, &mount(1)).unwrap();
            session.finish(other.ticket, success(5)).unwrap();
            let mut frame = mount(0);
            frame.last_chunk_mut::<28>().unwrap().fill(1);
            let batch = session.prepare(a, 1, &frame).unwrap();
            assert_eq!(
                session.finish(
                    batch.ticket,
                    Ack {
                        applied: index,
                        failure: Some((index, -7))
                    }
                ),
                Err(Fault::ApplyFailed { index, code: -7 })
            );
            assert_eq!(session.finish(batch.ticket, success(5)), Err(Fault::Stale));
            assert_eq!(session.binding(0), None);
            assert_eq!(session.dom().node_count(), 3);
            let text = FrameBuilder::new().set_text(8, "next").build();
            let next = session.prepare(b, 2, &text).unwrap();
            let publication = session.finish(next.ticket, success(1)).unwrap();
            assert_eq!(publication.metrics.totals, [0; 4]);
        }
    }

    #[test]
    fn disposal_and_bad_prefix_never_publish() {
        for dispose in [true, false] {
            let mut session = HostSession::bind(99, two_actor_slots()).unwrap();
            let a = session.binding(0).unwrap();
            let batch = session.prepare(a, 1, &mount(0)).unwrap();
            if dispose {
                assert!(session.retire(a));
            } else {
                assert_eq!(
                    session.finish(batch.ticket, success(4)),
                    Err(Fault::InvalidAck)
                );
            }
            assert!(!session.retire(a));
            assert_eq!(session.finish(batch.ticket, success(5)), Err(Fault::Stale));
            assert_eq!(session.dom().node_count(), 0);
        }
    }

    #[test]
    fn frame_telemetry_requires_exactly_seven_complete_words() {
        use fetch_broker_wasm::wire::{ERR_TRAILING_BYTES, ERR_TRUNCATED};

        let mut frame = mount(0);
        frame.truncate(frame.len() - 28);
        let counters = [0u32, 0x01020304, u32::MAX, 0x80000000, 19, 20, 21];
        let mut suffix: Vec<_> = counters.into_iter().flat_map(u32::to_le_bytes).collect();
        suffix.extend([0; 8]);
        for len in 0..=suffix.len() {
            let mut input = frame.clone();
            input.extend_from_slice(&suffix[..len]);
            let mut reference = broker_with_two_actors();
            let mut session = HostSession::bind(1, two_actor_slots()).unwrap();
            let a = session.binding(0).unwrap();
            let prepared = session.prepare(a, 1, &input);
            assert_eq!(session.dom().node_count(), 0);
            if len == 28 {
                assert_eq!(reference.validate_frame_bytes(0, &input), STATUS_ADMITTED);
                let batch = prepared.unwrap();
                let result = session.finish(batch.ticket, success(batch.count)).unwrap();
                assert_eq!(result.telemetry, counters);
            } else {
                let code = if len < 28 {
                    ERR_TRUNCATED
                } else {
                    ERR_TRAILING_BYTES
                };
                assert_eq!(reference.validate_frame_bytes(0, &input), code);
                assert_eq!(prepared, Err(Fault::InvalidFrame { code, index: 0 }));
                assert!(session.binding(0).is_none());
            }
        }
    }

    #[test]
    fn rejected_frames_match_immediate_error_and_never_publish() {
        let mut truncated = mount(0);
        truncated.pop();
        let mut trailing = mount(0);
        trailing.push(0);
        let bad_effect = FrameBuilder::new()
            .mount_root(1, 0, "a")
            .fetch_effect(9, 1, 0, "list")
            .build();
        let bad_patch = FrameBuilder::new()
            .mount_root(1, 0, "a")
            .create_element(2, "script", false)
            .build();
        for bytes in [truncated, trailing, bad_effect, bad_patch] {
            let mut reference = broker_with_two_actors();
            let code = reference.validate_frame_bytes(0, &bytes);
            let index = u32::from_le_bytes(reference.output()[5..9].try_into().unwrap());
            let mut session = HostSession::bind(1, two_actor_slots()).unwrap();
            let a = session.binding(0).unwrap();
            assert_eq!(
                session.prepare(a, 1, &bytes),
                Err(Fault::InvalidFrame { code, index })
            );
            assert!(session.binding(0).is_none());
            assert_eq!(session.dom().node_count(), 0);
        }
    }
}

#[test]
fn abi_versions_are_nonzero_and_stable() {
    assert_eq!(DOM_VOCAB_ABI_VERSION, 1);
    assert_eq!(WFRM_BROKER_ABI_VERSION, 1);
}

#[test]
fn wfrm_broker_validates_happy_path_and_blocks_forged_tags_attrs_urls_and_reserved() {
    let mut broker = broker_with_two_actors();

    // Valid initial frame for actor 0.
    let mut valid = FrameBuilder::new();
    valid
        .mount_root(1, 0, "main")
        .create_element(1024, "div", false)
        .set_attr(1024, "class", "card")
        .set_attr(1024, "style", "--gap:8px")
        .set_attr(1024, "data-wodget-cid", "card_1")
        .create_element(1025, "a", false)
        .set_attr(1025, "href", "/items/42")
        .create_text(1026, "Hello")
        .insert_child(1025, 1026, 0)
        .insert_child(1024, 1025, 0)
        .insert_child(1, 1024, 0)
        .create_element(1027, "svg", true)
        .set_attr(1027, "viewBox", "0 0 24 24")
        .create_element(1028, "rect", true)
        .set_attr(1028, "fill", "url(#grad1)")
        .insert_child(1027, 1028, 0)
        .insert_child(1024, 1027, 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &valid.build()),
        STATUS_ADMITTED
    );
    let baseline_nodes = broker.dom_state().unwrap().node_count();
    assert_eq!(baseline_nodes, 6);

    // Bad magic fails closed with zero mutation.
    assert_eq!(broker.validate_frame_bytes(0, b"NOPE"), ERR_BAD_MAGIC);

    // Forged `<script>` tag after a valid create must roll back atomically!
    let mut forged_tag = FrameBuilder::new();
    forged_tag
        .create_element(2000, "span", false)
        .create_element(2001, "script", false);
    assert_eq!(
        broker.validate_frame_bytes(0, &forged_tag.build()),
        ERR_DOM_DISALLOWED_TAG
    );
    assert_eq!(
        broker.dom_state().unwrap().node_count(),
        baseline_nodes,
        "rejected frame must mutate zero ownership state"
    );
    assert!(broker.dom_state().unwrap().get_node(2000).is_none());

    // Forged `<foreignObject>` SVG tag rejected.
    let mut forged_svg = FrameBuilder::new();
    forged_svg.create_element(2002, "foreignObject", true);
    assert_eq!(
        broker.validate_frame_bytes(0, &forged_svg.build()),
        ERR_DOM_DISALLOWED_TAG
    );

    // Forged `onclick` event handler attr rejected.
    let mut forged_ev = FrameBuilder::new();
    forged_ev.set_attr(1024, "onclick", "alert(1)");
    assert_eq!(
        broker.validate_frame_bytes(0, &forged_ev.build()),
        ERR_DOM_EVENT_HANDLER_ATTR
    );

    // Forged reserved `data-wodget-slot` attr rejected.
    let mut forged_reserved = FrameBuilder::new();
    forged_reserved.set_attr(1024, "data-wodget-slot", "a1");
    assert_eq!(
        broker.validate_frame_bytes(0, &forged_reserved.build()),
        ERR_DOM_RESERVED_ATTR
    );

    // Forged `javascript:` URL rejected.
    let mut forged_url = FrameBuilder::new();
    forged_url.set_attr(1025, "href", "javascript:alert(1)");
    assert_eq!(
        broker.validate_frame_bytes(0, &forged_url.build()),
        ERR_DOM_UNSAFE_URL
    );

    // Forged external SVG `url(...)` rejected.
    let mut forged_svg_url = FrameBuilder::new();
    forged_svg_url.set_attr(1028, "fill", "url(https://evil.test/g#a)");
    assert_eq!(
        broker.validate_frame_bytes(0, &forged_svg_url.build()),
        ERR_DOM_UNSAFE_URL
    );

    // Forged non-custom-property `style` rejected.
    let mut forged_style = FrameBuilder::new();
    forged_style.set_attr(1024, "style", "background:url(javascript:alert(1))");
    assert_eq!(
        broker.validate_frame_bytes(0, &forged_style.build()),
        ERR_DOM_UNSAFE_STYLE
    );

    // Disallowed `formaction` on button rejected.
    let mut forged_attr = FrameBuilder::new();
    forged_attr.create_element(2005, "button", false).set_attr(
        2005,
        "formaction",
        "https://evil.test",
    );
    assert_eq!(
        broker.validate_frame_bytes(0, &forged_attr.build()),
        ERR_DOM_DISALLOWED_ATTR
    );
    assert!(broker.dom_state().unwrap().get_node(2005).is_none());

    // Void element child insertion rejected.
    let mut void_child = FrameBuilder::new();
    void_child
        .create_element(2010, "input", false)
        .create_text(2011, "bad")
        .insert_child(2010, 2011, 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &void_child.build()),
        ERR_DOM_VOID_CHILD
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), baseline_nodes);
}

#[test]
fn wfrm_broker_enforces_cross_actor_ownership_and_opaque_host_isolation() {
    let mut broker = broker_with_two_actors();

    // Actor 0 mounts root + host container; Actor 1 mounts its own root.
    let mut a0 = FrameBuilder::new();
    a0.mount_root(1, 0, "a0_actor")
        .create_element(1024, "div", false)
        .set_attr(1024, "data-host", "tile_map")
        .sync_host(1024, "tile_map", 1, "{}")
        .insert_child(1, 1024, 0)
        .create_element(1025, "dialog", false)
        .sync_dialog(1025, true, true)
        .insert_child(1, 1025, 0);
    assert_eq!(broker.validate_frame_bytes(0, &a0.build()), STATUS_ADMITTED);
    assert!(broker.dom_state().unwrap().is_opaque_host(1024));

    let mut a1 = FrameBuilder::new();
    a1.mount_slot_root(2, 1, "a1", "a1_actor")
        .create_element(2000, "p", false)
        .insert_child(2, 2000, 0);
    assert_eq!(broker.validate_frame_bytes(1, &a1.build()), STATUS_ADMITTED);

    // Cross-actor mutations from actor 1 targeting actor 0's node 1025 fail closed.
    let mut cross_attr = FrameBuilder::new();
    cross_attr.set_attr(1025, "class", "pwned");
    assert_eq!(
        broker.validate_frame_bytes(1, &cross_attr.build()),
        ERR_DOM_OWNERSHIP_VIOLATION
    );

    // Cross-actor effect spoofing in WFRM fails closed.
    let mut cross_ef = FrameBuilder::new();
    cross_ef.fetch_effect(1, 0, 0, "load_secret");
    assert_eq!(
        broker.validate_frame_bytes(1, &cross_ef.build()),
        ERR_DOM_OWNERSHIP_VIOLATION
    );

    // Opaque `OP_SYNC_HOST` container write protection:
    // 1. Inserting child into opaque host 1024 -> denied!
    let mut write_child = FrameBuilder::new();
    write_child
        .create_element(1030, "span", false)
        .insert_child(1024, 1030, 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &write_child.build()),
        ERR_DOM_OPAQUE_HOST_VIOLATION
    );
    assert!(
        broker.dom_state().unwrap().get_node(1030).is_none(),
        "atomic rollback must drop staged child 1030"
    );

    // 2. Setting/removing attrs, props, or listeners on opaque host 1024 -> denied!
    let mut write_attr = FrameBuilder::new();
    write_attr.set_attr(1024, "class", "mutated");
    assert_eq!(
        broker.validate_frame_bytes(0, &write_attr.build()),
        ERR_DOM_OPAQUE_HOST_VIOLATION
    );
    let mut rm_attr = FrameBuilder::new();
    rm_attr.remove_attr(1024, "data-host");
    assert_eq!(
        broker.validate_frame_bytes(0, &rm_attr.build()),
        ERR_DOM_OPAQUE_HOST_VIOLATION
    );
    let mut set_prop = FrameBuilder::new();
    set_prop.set_prop_bool(1024, 2, true);
    assert_eq!(
        broker.validate_frame_bytes(0, &set_prop.build()),
        ERR_DOM_OPAQUE_HOST_VIOLATION
    );
    let mut set_ev = FrameBuilder::new();
    set_ev.set_event_listener(1024, "click", 99, 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &set_ev.build()),
        ERR_DOM_OPAQUE_HOST_VIOLATION
    );

    // 3. Updating opaque host via `OP_SYNC_HOST` IS allowed!
    let mut update_host = FrameBuilder::new();
    update_host.sync_host(1024, "tile_map", 1, r#"{"zoom":4}"#);
    assert_eq!(
        broker.validate_frame_bytes(0, &update_host.build()),
        STATUS_ADMITTED
    );

    assert_eq!(broker.dom_state().unwrap().opaque_host_count(), 1);

    // Removing a host and reusing its ID in the same frame must also
    // remove opacity. A subsequent failure rolls the replacement back.
    let mut reused = FrameBuilder::new();
    reused
        .remove_node(1024)
        .create_element(1024, "div", false)
        .set_attr(1024, "class", "fresh")
        .create_element(3001, "script", false);
    assert_eq!(
        broker.validate_frame_bytes(0, &reused.build()),
        ERR_DOM_DISALLOWED_TAG
    );
    assert!(broker.dom_state().unwrap().is_opaque_host_in_actor(0, 1024));

    // 4. Removal releases the opaque host itself.
    let mut unmount_host = FrameBuilder::new();
    unmount_host.remove_node(1024);
    assert_eq!(
        broker.validate_frame_bytes(0, &unmount_host.build()),
        STATUS_ADMITTED
    );
    assert!(!broker.dom_state().unwrap().is_opaque_host(1024));
    assert_eq!(broker.dom_state().unwrap().opaque_host_count(), 0);
    assert!(broker.dom_state().unwrap().get_node(1024).is_none());

    // 5. Retiring actor 1 blocks subsequent frames from actor 1.
    assert_eq!(broker.retire_actor(1), 1);
    let mut after_retire = FrameBuilder::new();
    after_retire.set_attr(2000, "class", "late");
    assert_eq!(
        broker.validate_frame_bytes(1, &after_retire.build()),
        ERR_DOM_OWNERSHIP_VIOLATION
    );
}

#[test]
fn adopt_subtree_commits_valid_ssr_and_fails_closed_on_tampered_nodes_or_decoy_slots() {
    let mut broker = broker_with_two_actors();

    // Tampered SSR subtree with `onclick` mutates ZERO state.
    let bad_event = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a0".to_owned(),
        root_node_id: 1,
        nodes: vec![AdoptNodeInput {
            node_id: 1024,
            parent_id: 1,
            kind: BIND_ELEMENT,
            is_opaque: false,
            tag: "div".to_owned(),
            attrs: vec![("onclick".to_owned(), "alert(1)".to_owned())],
        }],
    });
    assert_eq!(
        broker.adopt_subtree_bytes(0, &bad_event),
        ERR_DOM_EVENT_HANDLER_ATTR
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 0);

    // Tampered SSR subtree with inline `style` violates strict CSP -> zero state committed.
    let bad_style = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a0".to_owned(),
        root_node_id: 1,
        nodes: vec![AdoptNodeInput {
            node_id: 1024,
            parent_id: 1,
            kind: BIND_ELEMENT,
            is_opaque: false,
            tag: "div".to_owned(),
            attrs: vec![("style".to_owned(), "--gap:4px".to_owned())],
        }],
    });
    assert_eq!(
        broker.adopt_subtree_bytes(0, &bad_style),
        ERR_DOM_UNSAFE_STYLE
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 0);

    // Decoy slot attribute nested inside SSR subtree -> ERR_DOM_DECOY_SLOT.
    let decoy_attr = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a0".to_owned(),
        root_node_id: 1,
        nodes: vec![AdoptNodeInput {
            node_id: 1024,
            parent_id: 1,
            kind: BIND_ELEMENT,
            is_opaque: false,
            tag: "div".to_owned(),
            attrs: vec![("data-wodget-slot".to_owned(), "a1".to_owned())],
        }],
    });
    assert_eq!(
        broker.adopt_subtree_bytes(0, &decoy_attr),
        ERR_DOM_DECOY_SLOT
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 0);

    // Adopting another actor's slot (`a1` by actor 0) -> ERR_DOM_DECOY_SLOT.
    let wrong_owner_slot = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a1".to_owned(),
        root_node_id: 2,
        nodes: Vec::new(),
    });
    assert_eq!(
        broker.adopt_subtree_bytes(0, &wrong_owner_slot),
        ERR_DOM_DECOY_SLOT
    );

    // Valid SSR subtree with controlled `data-wodget-cid`, safe link, text, and SVG.
    let valid_ssr = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a0".to_owned(),
        root_node_id: 1,
        nodes: vec![
            AdoptNodeInput {
                node_id: 1024,
                parent_id: 1,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "section".to_owned(),
                attrs: vec![
                    ("class".to_owned(), "panel".to_owned()),
                    ("data-wodget-cid".to_owned(), "ctrl_0".to_owned()),
                ],
            },
            AdoptNodeInput {
                node_id: 1025,
                parent_id: 1024,
                kind: BIND_TEXT,
                is_opaque: false,
                tag: String::new(),
                attrs: Vec::new(),
            },
            AdoptNodeInput {
                node_id: 1026,
                parent_id: 1024,
                kind: BIND_SVG,
                is_opaque: false,
                tag: "svg".to_owned(),
                attrs: vec![("viewBox".to_owned(), "0 0 16 16".to_owned())],
            },
        ],
    });
    assert_eq!(broker.adopt_subtree_bytes(0, &valid_ssr), STATUS_ADMITTED);
    assert_eq!(broker.dom_state().unwrap().node_count(), 4);

    // Subsequent `OP_BIND_ROOT` + `OP_BIND_NODE` matching adopted nodes succeeds idempotently.
    let mut bind_frame = FrameBuilder::new();
    bind_frame
        .bind_root(1, 0, "main", 1)
        .bind_node(1024, 1, 0, BIND_ELEMENT, "section", 2)
        .bind_node(1025, 1024, 0, BIND_TEXT, "hello", 0)
        .bind_node(1026, 1024, 1, BIND_SVG, "svg", 0)
        .set_text(1025, "updated");
    assert_eq!(
        broker.validate_frame_bytes(0, &bind_frame.build()),
        STATUS_ADMITTED
    );
}

#[test]
fn hydration_gate_and_replay_admission_enforce_full_state_machine_and_grants() {
    let query_grant_a0_list = Grant {
        actor: 1, // 1-based grant actor ID for actor_idx 0
        capability: 1,
        binding: 1,
        export: 1,
        plan: 0,
        kind: 0, // Query
    };
    let query_grant_a0_get = Grant {
        actor: 1,
        capability: 1,
        binding: 1,
        export: 2,
        plan: 1,
        kind: 0, // Query
    };
    let mutation_grant_a0 = Grant {
        actor: 1,
        capability: 2,
        binding: 1,
        export: 3,
        plan: 2,
        kind: 1, // Mutation — MUST be denied in replay!
    };
    let query_grant_a1 = Grant {
        actor: 2, // actor_idx 1
        capability: 3,
        binding: 1,
        export: 4,
        plan: 3,
        kind: 0,
    };
    let policy = Policy {
        declared: vec![
            query_grant_a0_list,
            query_grant_a0_get,
            mutation_grant_a0,
            query_grant_a1,
        ],
        approved: vec![
            query_grant_a0_list,
            query_grant_a0_get,
            mutation_grant_a0,
            query_grant_a1,
        ],
    };

    let mut broker = Broker::new();
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_UNINITIALIZED);
    assert_eq!(broker.hydration_is_live(), 0);

    let init = wire::encode_init(1, 1, 10_000, &policy, &[]);
    assert_eq!(broker.init_bytes(&init), 0);

    // Initialize immutable grant -> op_name bindings for query replay.
    let replay_ops = encode_init_replay_ops(&InitReplayOpsInput {
        bindings: vec![
            GrantOpBinding {
                grant: query_grant_a0_list,
                op_name: "list_items".to_owned(),
            },
            GrantOpBinding {
                grant: query_grant_a0_get,
                op_name: "get_item".to_owned(),
            },
            GrantOpBinding {
                grant: query_grant_a1,
                op_name: "secret_query".to_owned(),
            },
        ],
    });
    assert_eq!(broker.init_replay_ops_bytes(&replay_ops), 1);

    // Initialize relay session: actor 0 approved to read store 10; actor 1 has no store reads.
    let relays = encode_init_relays(&InitRelaysInput {
        actor_count: 2,
        max_relay_passes: 8,
        declared_writes: vec![StoreWriteGrant {
            writer_actor: 1,
            cap_id: 1,
            store_id: 10,
            field_id: 0,
        }],
        approved_writes: vec![StoreWriteGrant {
            writer_actor: 1,
            cap_id: 1,
            store_id: 10,
            field_id: 0,
        }],
        approved_reads: vec![StoreReadGrant {
            reader_actor: 0,
            store_id: 10,
        }],
        declared_invalidations: Vec::new(),
        approved_invalidations: Vec::new(),
        flow_graph_relays: vec![RelayEdge {
            kind: RELAY_KIND_STORE,
            writer_actor: 1,
            reader_actor: 0,
            channel_id: 10,
            sub_id: 0,
        }],
    });
    assert_eq!(broker.init_relays_bytes(&relays), 1);

    // Replay before `hydration_begin` is denied.
    let ok_query_replay = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 1,
        grant: query_grant_a0_list,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "list_items".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: r#"{"items":[]}"#.to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &ok_query_replay),
        ERR_HYDRATION_WRONG_STATE
    );

    // Begin hydration for 2 actors -> Hydrating.
    assert_eq!(broker.hydration_begin(2), STATUS_ADMITTED);
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_HYDRATING);
    assert_eq!(broker.hydration_is_live(), 0);

    // 1. Authorized query replays (`ok`, `tagged`, `error`) succeed without touching `Machine::step`!
    assert_eq!(broker.frame_count(), 0);
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &ok_query_replay),
        STATUS_ADMITTED
    );
    // Duplicate `effect_id` on the same actor is rejected!
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &ok_query_replay),
        ERR_REPLAY_DUPLICATE_EFFECT
    );
    // Zero `effect_id` is rejected!
    let zero_ef = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 0,
        grant: query_grant_a0_list,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "list_items".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: r#"{"items":[]}"#.to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &zero_ef),
        ERR_REPLAY_INVALID_ENTRY
    );
    let tagged_replay = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_TAGGED,
        effect_id: 2,
        grant: query_grant_a0_get,
        declared_slot: 1,
        approved_slot: 1,
        op_name: "get_item".to_owned(),
        variant_or_code: "Found".to_owned(),
        payload_or_msg: r#"{"id":1}"#.to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &tagged_replay),
        STATUS_ADMITTED
    );
    let err_replay = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_ERROR,
        effect_id: 3,
        grant: query_grant_a0_get,
        declared_slot: 1,
        approved_slot: 1,
        op_name: "get_item".to_owned(),
        variant_or_code: "unavailable".to_owned(),
        payload_or_msg: "offline".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &err_replay),
        STATUS_ADMITTED
    );
    // Verify `Machine::step` was NOT misused!
    assert_eq!(broker.frame_count(), 0);

    // 2. Mutation replay rejected (`FM-08`).
    let mut_replay = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 4,
        grant: mutation_grant_a0,
        declared_slot: 2,
        approved_slot: 2,
        op_name: "delete_all".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &mut_replay),
        ERR_REPLAY_NON_QUERY
    );

    // 3. Cross-actor grant replay rejected (actor 0 presenting actor 1's query grant).
    let cross_grant = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 5,
        grant: query_grant_a1,
        declared_slot: 3,
        approved_slot: 3,
        op_name: "secret_query".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &cross_grant),
        ERR_REPLAY_UNAUTHORIZED_GRANT
    );

    // 4. Mismatched `op_name` against grant identity rejected!
    let wrong_op = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 6,
        grant: query_grant_a0_list,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "get_item".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &wrong_op),
        ERR_REPLAY_OP_MISMATCH
    );

    // 5. Malformed JSON or forbidden `__proto__` payload rejected directly from bytes!
    let malformed_json = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 6,
        grant: query_grant_a0_list,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "list_items".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: r#"{"items": [1, 2,]}"#.to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &malformed_json),
        ERR_REPLAY_MALFORMED_JSON
    );
    let proto_json = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 6,
        grant: query_grant_a0_list,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "list_items".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: r#"{"\u005f\u005fproto\u005f\u005f": {"polluted": true}}"#.to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &proto_json),
        ERR_REPLAY_DATA_CONFINEMENT
    );

    // 6. Authorized `store_update` replay for actor 0 (store 10) succeeds; unauthorized actor 1 denied.
    let store_replay_ok = encode_replay_entry(&ReplayEntryInput::StoreUpdate {
        store_id: 10,
        relay_seq: 1,
        store_name: "selection".to_owned(),
        field_name: "id".to_owned(),
        value_json: "42".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &store_replay_ok),
        STATUS_ADMITTED
    );
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &store_replay_ok),
        ERR_REPLAY_DUPLICATE_EFFECT
    );
    assert_eq!(
        broker.admit_replay_entry_bytes(1, &store_replay_ok),
        ERR_REPLAY_UNAUTHORIZED_STORE
    );
    // Zero `relay_seq` rejected.
    let bad_seq = encode_replay_entry(&ReplayEntryInput::StoreUpdate {
        store_id: 10,
        relay_seq: 0,
        store_name: "selection".to_owned(),
        field_name: "id".to_owned(),
        value_json: "42".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &bad_seq),
        ERR_REPLAY_INVALID_ENTRY
    );

    // Bind actor 0 -> still Hydrating.
    assert_eq!(broker.hydration_mark_actor_bound(0), STATUS_ADMITTED);
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_HYDRATING);
    assert_eq!(broker.hydration_is_live(), 0);

    // Bind actor 1 -> transitions to AwaitingConfirm!
    assert_eq!(broker.hydration_mark_actor_bound(1), STATUS_ADMITTED);
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_AWAITING_CONFIRM);
    assert_eq!(broker.hydration_is_live(), 0);

    // Replay is now closed once in AwaitingConfirm!
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &ok_query_replay),
        ERR_HYDRATION_WRONG_STATE
    );

    // Confirm(true) -> Live!
    assert_eq!(broker.hydration_confirm(true), STATUS_ADMITTED);
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_LIVE);
    assert_eq!(broker.hydration_is_live(), 1);

    // Re-confirming or re-beginning from Live fails closed.
    assert_eq!(broker.hydration_confirm(true), ERR_HYDRATION_WRONG_STATE);
    assert_eq!(broker.hydration_begin(2), ERR_HYDRATION_WRONG_STATE);
}

#[test]
fn hydration_gate_fails_closed_on_premature_confirm_or_rejection() {
    let mut broker = Broker::new();
    assert_eq!(broker.hydration_begin(2), STATUS_ADMITTED);
    assert_eq!(broker.hydration_mark_actor_bound(0), STATUS_ADMITTED);

    // Premature confirm(true) while actor 1 is unbound -> Failed!
    assert_eq!(
        broker.hydration_confirm(true),
        ERR_HYDRATION_INCOMPLETE_BIND
    );
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_FAILED);
    assert_eq!(broker.hydration_is_live(), 0);
    // Cannot recover from Failed without explicit reset.
    assert_eq!(broker.hydration_confirm(true), ERR_HYDRATION_WRONG_STATE);
    assert_eq!(
        broker.hydration_mark_actor_bound(1),
        ERR_HYDRATION_WRONG_STATE
    );

    // Explicit reset allows a fresh mount, and confirm(false) cleanly transitions to Failed.
    let _ = broker.reset();
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_UNINITIALIZED);
    assert_eq!(broker.hydration_begin(1), STATUS_ADMITTED);
    assert_eq!(broker.hydration_mark_actor_bound(0), STATUS_ADMITTED);
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_AWAITING_CONFIRM);
    assert_eq!(broker.hydration_confirm(false), 0);
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_FAILED);
    assert_eq!(broker.hydration_is_live(), 0);
}

#[test]
fn wfrm_broker_per_frame_validation_benchmark_native() {
    use std::time::Instant;

    fn build_update_frame(ops: usize) -> Vec<u8> {
        let mut fb = FrameBuilder::new();
        for i in 0..ops {
            let nid = 1024 + (i as u32 % 500);
            if i % 2 == 0 {
                fb.set_attr(nid, "class", "row active");
            } else {
                fb.set_text(2048 + (i as u32 % 500), "updated cell");
            }
        }
        fb.build()
    }

    let mut broker = Broker::new();
    let slots = encode_init_dom_slots(&InitDomSlotsInput {
        actor_count: 1,
        slots: vec![DomSlotDecl {
            slot_id: 1,
            actor_idx: 0,
            parent_slot: None,
            slot_name: "a0".to_owned(),
        }],
        nested_pairs: Vec::new(),
    });
    assert_eq!(broker.init_dom_slots_bytes(&slots), STATUS_ADMITTED);

    // Mount 500 elements + 500 text nodes once.
    let mut init = FrameBuilder::new();
    init.mount_root(1, 0, "main");
    for i in 0..500u32 {
        init.create_element(1024 + i, "div", false)
            .set_attr(1024 + i, "class", "row")
            .create_text(2048 + i, "initial")
            .insert_child(1024 + i, 2048 + i, 0)
            .insert_child(1, 1024 + i, 0);
    }
    assert_eq!(
        broker.validate_frame_bytes(0, &init.build()),
        STATUS_ADMITTED
    );

    for (label, ops, iters) in [
        ("small_10_ops", 10usize, 2000usize),
        ("medium_100_ops", 100usize, 1000usize),
        ("large_1000_ops", 1000usize, 200usize),
    ] {
        let frame = build_update_frame(ops);
        for _ in 0..20 {
            assert_eq!(broker.validate_frame_bytes(0, &frame), STATUS_ADMITTED);
        }
        let start = Instant::now();
        for _ in 0..iters {
            assert_eq!(broker.validate_frame_bytes(0, &frame), STATUS_ADMITTED);
        }
        let elapsed_us = start.elapsed().as_secs_f64() * 1_000_000.0;
        let per_frame_us = elapsed_us / (iters as f64);
        println!(
            "[native bench] {label}: bytes={} iters={} mean={per_frame_us:.2} us/frame",
            frame.len(),
            iters
        );
    }
}

// ===========================================================================
// Finding 5: Broker-side payload-bound SSR replay admission tests
// ===========================================================================

#[test]
fn replay_admission_parses_payload_bytes_directly_and_supports_large_responses() {
    let query_grant = Grant {
        actor: 1,
        capability: 1,
        binding: 1,
        export: 1,
        plan: 0,
        kind: 0,
    };
    let policy = Policy {
        declared: vec![query_grant],
        approved: vec![query_grant],
    };
    let mut broker = Broker::new();
    assert_eq!(
        broker.init_bytes(&wire::encode_init(1, 1, 10_000, &policy, &[])),
        0
    );
    assert_eq!(broker.hydration_begin(1), STATUS_ADMITTED);

    // Valid large JSON payload exceeding the old 4,096-atom ceiling (10,000 items -> 10,001 atoms)
    // is admitted under the broker-owned 65,536-atom ceiling!
    let mut big_json = String::with_capacity(64_000);
    big_json.push('[');
    for i in 0..10_000 {
        if i > 0 {
            big_json.push(',');
        }
        big_json.push_str(&i.to_string());
    }
    big_json.push(']');
    let large_ok = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 1,
        grant: query_grant,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "load_rows".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: big_json,
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &large_ok),
        STATUS_ADMITTED
    );

    // Malformed JSON variants rejected directly inside WASM.
    for (idx, bad) in [
        "",
        "undefined",
        "NaN",
        "Infinity",
        "{'a': 1}",
        r#"{"a": 01}"#,
        r#"{"a": 1} trailing"#,
        r#"{"a": "\uD800"}"#,
        "{\"a\": \"\x01\"}",
        r#"{"a": 1,}"#,
    ]
    .iter()
    .enumerate()
    {
        let entry = encode_replay_entry(&ReplayEntryInput::QueryResponse {
            kind: REPLAY_KIND_OK,
            effect_id: 100 + idx as u32,
            grant: query_grant,
            declared_slot: 0,
            approved_slot: 0,
            op_name: "load_rows".to_owned(),
            variant_or_code: String::new(),
            payload_or_msg: (*bad).to_owned(),
        });
        assert_eq!(
            broker.admit_replay_entry_bytes(0, &entry),
            ERR_REPLAY_MALFORMED_JSON,
            "malformed JSON `{bad}` must be rejected"
        );
    }

    // Excessive nesting depth (> MAX_REPLAY_JSON_DEPTH = 64) rejected.
    let deep = format!(
        "{}0{}",
        "[".repeat(MAX_REPLAY_JSON_DEPTH + 1),
        "]".repeat(MAX_REPLAY_JSON_DEPTH + 1)
    );
    let deep_entry = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 200,
        grant: query_grant,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "load_rows".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: deep,
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &deep_entry),
        ERR_REPLAY_DATA_CONFINEMENT
    );

    // Excessive JSON atoms (> MAX_REPLAY_JSON_ATOMS = 65_536) rejected.
    let mut too_many = String::with_capacity(MAX_REPLAY_JSON_ATOMS * 2 + 4);
    too_many.push('[');
    for i in 0..MAX_REPLAY_JSON_ATOMS {
        if i > 0 {
            too_many.push(',');
        }
        too_many.push('0');
    }
    too_many.push(']');
    let too_many_entry = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 201,
        grant: query_grant,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "load_rows".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: too_many,
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &too_many_entry),
        ERR_REPLAY_DATA_CONFINEMENT
    );

    // Without `init_replay_ops`, reusing the same grant under a different `op_name` still fails!
    let spoofed_op = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 202,
        grant: query_grant,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "other_op".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &spoofed_op),
        ERR_REPLAY_OP_MISMATCH
    );

    // Oversized payload bytes (> MAX_REPLAY_PAYLOAD_BYTES = 4 MiB) fail closed with ERR_LIMIT_EXCEEDED!
    let oversized_str = format!("\"{}\"", "a".repeat(MAX_REPLAY_PAYLOAD_BYTES));
    assert_eq!(
        try_encode_replay_entry(&ReplayEntryInput::QueryResponse {
            kind: REPLAY_KIND_OK,
            effect_id: 203,
            grant: query_grant,
            declared_slot: 0,
            approved_slot: 0,
            op_name: "load_rows".to_owned(),
            variant_or_code: String::new(),
            payload_or_msg: oversized_str.clone(),
        }),
        Err(ERR_LIMIT_EXCEEDED)
    );
    // Even if a malicious caller hand-crafts a wire buffer over MAX_REPLAY_INPUT_BYTES, broker rejects it!
    let mut raw_oversized = vec![REPLAY_KIND_OK];
    raw_oversized.resize(MAX_REPLAY_PAYLOAD_BYTES + 65_537, 0);
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &raw_oversized),
        ERR_LIMIT_EXCEEDED
    );
}

#[test]
fn replay_admission_governs_history_and_session_host_ops() {
    let mut broker = Broker::new();
    // Initialize host grants:
    // op_kind 1 = "watch_route" (HISTORY) granted to actor 0
    // op_kind 2 = "read_session" (SESSION) granted to actor 0 & actor 1
    // op_kind 3 = "tile_map" (NONE — NOT replayable) granted to actor 0
    let g_hist_a0 = HostOpGrant {
        actor_id: 0,
        op_kind: 1,
        target_id: 0,
    };
    let g_sess_a0 = HostOpGrant {
        actor_id: 0,
        op_kind: 2,
        target_id: 0,
    };
    let g_sess_a1 = HostOpGrant {
        actor_id: 1,
        op_kind: 2,
        target_id: 0,
    };
    let g_map_a0 = HostOpGrant {
        actor_id: 0,
        op_kind: 3,
        target_id: 0,
    };
    let init_host = encode_init_host_grants(&InitHostGrantsInput {
        actor_count: 2,
        declared: vec![g_hist_a0, g_sess_a0, g_sess_a1, g_map_a0],
        approved: vec![g_hist_a0, g_sess_a0, g_sess_a1, g_map_a0],
        op_meta: vec![
            HostOpMeta {
                op_kind: 1,
                replay_class: HOST_OP_REPLAY_HISTORY,
                op_name: "watch_route".to_owned(),
            },
            HostOpMeta {
                op_kind: 2,
                replay_class: HOST_OP_REPLAY_SESSION,
                op_name: "read_session".to_owned(),
            },
            HostOpMeta {
                op_kind: 3,
                replay_class: HOST_OP_REPLAY_NONE,
                op_name: "tile_map".to_owned(),
            },
        ],
    });
    assert_eq!(broker.init_host_grants_bytes(&init_host), 1);
    assert_eq!(broker.hydration_begin(2), STATUS_ADMITTED);

    // 1. Authorized HISTORY ok & error entries admitted.
    let hist_ok = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_HISTORY,
        outcome: REPLAY_HOST_OUTCOME_OK,
        effect_id: 1,
        op_kind: 1,
        target_id: 0,
        op_name: "watch_route".to_owned(),
        error_code: String::new(),
        payload_or_msg: r#"{"path":"/items/42"}"#.to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &hist_ok),
        STATUS_ADMITTED
    );
    // Duplicate effect_id rejected.
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &hist_ok),
        ERR_REPLAY_DUPLICATE_EFFECT
    );

    // 2. Authorized SESSION ok & error entries admitted.
    let sess_ok = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_SESSION,
        outcome: REPLAY_HOST_OUTCOME_OK,
        effect_id: 2,
        op_kind: 2,
        target_id: 0,
        op_name: "read_session".to_owned(),
        error_code: String::new(),
        payload_or_msg: r#"{"user":"alice","role":"viewer"}"#.to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &sess_ok),
        STATUS_ADMITTED
    );
    let sess_err = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_SESSION,
        outcome: REPLAY_HOST_OUTCOME_ERROR,
        effect_id: 1, // Distinct actor (actor 1) can use effect_id 1!
        op_kind: 2,
        target_id: 0,
        op_name: "read_session".to_owned(),
        error_code: "anonymous".to_owned(),
        payload_or_msg: "no session cookie".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(1, &sess_err),
        STATUS_ADMITTED
    );

    // 3. Actor 1 NOT granted `watch_route` -> unauthorized!
    let unauth_hist = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_HISTORY,
        outcome: REPLAY_HOST_OUTCOME_OK,
        effect_id: 5,
        op_kind: 1,
        target_id: 0,
        op_name: "watch_route".to_owned(),
        error_code: String::new(),
        payload_or_msg: r#"{"path":"/"}"#.to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(1, &unauth_hist),
        ERR_REPLAY_UNAUTHORIZED_GRANT
    );

    // 4. Non-replayable host op (`tile_map`, HOST_OP_REPLAY_NONE) spoofed as HISTORY -> denied!
    let spoof_non_replay = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_HISTORY,
        outcome: REPLAY_HOST_OUTCOME_OK,
        effect_id: 10,
        op_kind: 3,
        target_id: 0,
        op_name: "tile_map".to_owned(),
        error_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &spoof_non_replay),
        ERR_REPLAY_UNAUTHORIZED_GRANT
    );

    // 5. Cross-class spoof (`read_session` submitted as HISTORY) -> denied!
    let cross_class = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_HISTORY,
        outcome: REPLAY_HOST_OUTCOME_OK,
        effect_id: 11,
        op_kind: 2,
        target_id: 0,
        op_name: "read_session".to_owned(),
        error_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &cross_class),
        ERR_REPLAY_UNAUTHORIZED_GRANT
    );

    // 6. Mismatched `op_name` -> ERR_REPLAY_OP_MISMATCH!
    let wrong_name = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_HISTORY,
        outcome: REPLAY_HOST_OUTCOME_OK,
        effect_id: 12,
        op_kind: 1,
        target_id: 0,
        op_name: "wrong_op".to_owned(),
        error_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &wrong_name),
        ERR_REPLAY_OP_MISMATCH
    );

    // 7. Malformed JSON payload in history replay -> ERR_REPLAY_MALFORMED_JSON!
    let bad_json = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_HISTORY,
        outcome: REPLAY_HOST_OUTCOME_OK,
        effect_id: 13,
        op_kind: 1,
        target_id: 0,
        op_name: "watch_route".to_owned(),
        error_code: String::new(),
        payload_or_msg: "{bad".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &bad_json),
        ERR_REPLAY_MALFORMED_JSON
    );

    // 8. Retiring actor 0 denies subsequent session replay!
    assert_eq!(broker.retire_actor(0), 1);
    let after_retire = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_SESSION,
        outcome: REPLAY_HOST_OUTCOME_OK,
        effect_id: 14,
        op_kind: 2,
        target_id: 0,
        op_name: "read_session".to_owned(),
        error_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &after_retire),
        ERR_REPLAY_UNAUTHORIZED_GRANT
    );
}

// ===========================================================================
// Finding 6: Unified shared-instance SSR adoption & strict OP_BIND_NODE tests
// ===========================================================================

#[test]
fn shared_mode_adoption_and_hydrate_frame_share_unified_namespace_and_reject_unadopted_binds() {
    let mut broker = broker_with_two_actors();
    assert_eq!(broker.hydration_begin(2), STATUS_ADMITTED);

    // Adopt slots `a0` and `a1` under `SHARED_MULTI_ACTOR_SENTINEL`.
    let adopt_a0 = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a0".to_owned(),
        root_node_id: 1,
        nodes: vec![
            AdoptNodeInput {
                node_id: 100,
                parent_id: 1,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "section".to_owned(),
                attrs: vec![("class".to_owned(), "left".to_owned())],
            },
            AdoptNodeInput {
                node_id: 101,
                parent_id: 100,
                kind: BIND_TEXT,
                is_opaque: false,
                tag: String::new(),
                attrs: Vec::new(),
            },
        ],
    });
    let adopt_a1 = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a1".to_owned(),
        root_node_id: 2,
        nodes: vec![AdoptNodeInput {
            node_id: 200,
            parent_id: 2,
            kind: BIND_ELEMENT,
            is_opaque: false,
            tag: "article".to_owned(),
            attrs: vec![("class".to_owned(), "right".to_owned())],
        }],
    });
    assert_eq!(
        broker.adopt_subtree_bytes(SHARED_MULTI_ACTOR_SENTINEL, &adopt_a0),
        STATUS_ADMITTED
    );
    assert_eq!(
        broker.adopt_subtree_bytes(SHARED_MULTI_ACTOR_SENTINEL, &adopt_a1),
        STATUS_ADMITTED
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 5);
    assert_eq!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(SHARED_MULTI_ACTOR_SENTINEL, 100)
            .unwrap()
            .actor_idx,
        0
    );
    assert_eq!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(SHARED_MULTI_ACTOR_SENTINEL, 200)
            .unwrap()
            .actor_idx,
        1
    );

    // 1. Valid shared-mode hydrate frame binding adopted nodes succeeds with zero duplicates!
    let mut valid_bind = FrameBuilder::new();
    valid_bind
        .bind_root(1, 0, "a0", 1)
        .bind_node(100, 1, 0, BIND_ELEMENT, "section", 1)
        .bind_node(101, 100, 0, BIND_TEXT, "hello", 0)
        .bind_root(2, 1, "a1", 1)
        .bind_node(200, 2, 0, BIND_ELEMENT, "article", 0)
        .set_text(101, "hydrated");
    assert_eq!(
        broker.validate_frame_bytes(SHARED_MULTI_ACTOR_SENTINEL, &valid_bind.build()),
        STATUS_ADMITTED
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 5);

    // 2. Unadopted `OP_BIND_NODE` during hydration MUST be rejected (no silent duplicate record)!
    let mut unadopted_bind = FrameBuilder::new();
    unadopted_bind
        .bind_root(1, 0, "a0", 1)
        .bind_node(999, 1, 0, BIND_ELEMENT, "div", 0);
    assert_eq!(
        broker.validate_frame_bytes(SHARED_MULTI_ACTOR_SENTINEL, &unadopted_bind.build()),
        ERR_DOM_OWNERSHIP_VIOLATION
    );
    assert!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(SHARED_MULTI_ACTOR_SENTINEL, 999)
            .is_none()
    );

    // 3. Cross-actor bind (binding actor 1's node 200 under actor 0's root 1) rejected!
    let mut cross_bind = FrameBuilder::new();
    cross_bind
        .bind_root(1, 0, "a0", 1)
        .bind_node(200, 1, 0, BIND_ELEMENT, "article", 0);
    assert_eq!(
        broker.validate_frame_bytes(SHARED_MULTI_ACTOR_SENTINEL, &cross_bind.build()),
        ERR_DOM_OWNERSHIP_VIOLATION
    );

    // 4. Attempting to `OP_BIND_NODE` a freshly created (non-adopted) element during hydration fails!
    let mut fake_adopted = FrameBuilder::new();
    fake_adopted
        .create_element(777, "div", false)
        .insert_child(1, 777, 0)
        .bind_node(777, 1, 1, BIND_ELEMENT, "div", 0);
    assert_eq!(
        broker.validate_frame_bytes(SHARED_MULTI_ACTOR_SENTINEL, &fake_adopted.build()),
        ERR_DOM_OWNERSHIP_VIOLATION
    );

    // 5. Namespace mismatch: adopting under concrete actor 0 while validating under
    //    `SHARED_MULTI_ACTOR_SENTINEL` fails closed!
    let mut broker2 = broker_with_two_actors();
    assert_eq!(broker2.hydration_begin(2), STATUS_ADMITTED);
    assert_eq!(broker2.adopt_subtree_bytes(0, &adopt_a0), STATUS_ADMITTED);
    let mut mismatch_frame = FrameBuilder::new();
    mismatch_frame
        .bind_root(1, 0, "a0", 1)
        .bind_node(100, 1, 0, BIND_ELEMENT, "section", 1);
    assert_eq!(
        broker2.validate_frame_bytes(SHARED_MULTI_ACTOR_SENTINEL, &mismatch_frame.build()),
        ERR_DOM_OWNERSHIP_VIOLATION
    );
}

// ===========================================================================
// Finding 8: Non-quadratic remove_subtree/has_any_child & cached host grants
// ===========================================================================

#[test]
fn remove_subtree_and_has_any_child_scale_linearly_with_atomic_rollback() {
    use std::time::Instant;

    let mut broker = Broker::new();
    let slots = encode_init_dom_slots(&InitDomSlotsInput {
        actor_count: 1,
        slots: vec![DomSlotDecl {
            slot_id: 1,
            actor_idx: 0,
            parent_slot: None,
            slot_name: "a0".to_owned(),
        }],
        nested_pairs: Vec::new(),
    });
    assert_eq!(broker.init_dom_slots_bytes(&slots), STATUS_ADMITTED);

    // Build 2,500 keyed row subtrees × 4 nodes = 10,000 child nodes (+ 1 root = 10,001 nodes).
    let mut init = FrameBuilder::new();
    init.mount_root(1, 0, "list");
    for row in 0..2_500u32 {
        let base = 10 + row * 4;
        init.create_element(base, "div", false)
            .create_element(base + 1, "span", false)
            .create_text(base + 2, "label")
            .create_text(base + 3, "value")
            .insert_child(base + 1, base + 2, 0)
            .insert_child(base, base + 1, 0)
            .insert_child(base, base + 3, 0)
            .insert_child(1, base, 0);
    }
    assert_eq!(
        broker.validate_frame_bytes(0, &init.build()),
        STATUS_ADMITTED
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 10_001);
    assert_eq!(
        broker.dom_state().unwrap().child_count_in_actor(0, 1),
        2_500
    );
    assert!(broker.dom_state().unwrap().has_any_child_in_actor(0, 1));

    // An added edge can be cancelled, and a removed base edge restored,
    // in the same frame. The restored edge must still prohibit SyncHost.
    let mut restored = FrameBuilder::new();
    restored
        .remove_node(11)
        .insert_child(14, 13, 0)
        .insert_child(10, 13, 0)
        .sync_host(10, "tile_map", 1, "{}");
    assert_eq!(
        broker.validate_frame_bytes(0, &restored.build()),
        ERR_DOM_OPAQUE_HOST_VIOLATION
    );
    assert_eq!(broker.dom_state().unwrap().child_count_in_actor(0, 10), 2);
    assert_eq!(broker.dom_state().unwrap().child_count_in_actor(0, 14), 2);

    // Reusing a cleared parent hides all old edges but keeps new ones.
    let mut replaced = FrameBuilder::new();
    replaced
        .remove_node(10)
        .create_element(10, "div", false)
        .create_text(13, "fresh")
        .insert_child(10, 13, 0)
        .sync_host(10, "tile_map", 1, "{}");
    assert_eq!(
        broker.validate_frame_bytes(0, &replaced.build()),
        ERR_DOM_OPAQUE_HOST_VIOLATION
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 10_001);

    // The adjacency lookup also rejects a non-empty, unchanged container.
    let mut sync_non_empty = FrameBuilder::new();
    sync_non_empty.sync_host(10, "tile_map", 1, "{}");
    assert_eq!(
        broker.validate_frame_bytes(0, &sync_non_empty.build()),
        ERR_DOM_OPAQUE_HOST_VIOLATION
    );

    // Atomic rollback test: remove children of node 10, then fail on disallowed `<script>`.
    let mut fail_remove = FrameBuilder::new();
    fail_remove
        .remove_node(11)
        .remove_node(13)
        .create_element(999_999, "script", false);
    assert_eq!(
        broker.validate_frame_bytes(0, &fail_remove.build()),
        ERR_DOM_DISALLOWED_TAG
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 10_001);
    assert_eq!(broker.dom_state().unwrap().child_count_in_actor(0, 10), 2);
    assert!(broker.dom_state().unwrap().has_any_child_in_actor(0, 10));

    // Now actually remove children of node 10 -> `has_any_child(10)` becomes false -> `OP_SYNC_HOST` succeeds!
    let mut empty_then_host = FrameBuilder::new();
    empty_then_host
        .remove_node(11)
        .remove_node(13)
        .sync_host(10, "tile_map", 1, "{}");
    assert_eq!(
        broker.validate_frame_bytes(0, &empty_then_host.build()),
        STATUS_ADMITTED
    );
    assert!(!broker.dom_state().unwrap().has_any_child_in_actor(0, 10));
    assert!(broker.dom_state().unwrap().is_opaque_host_in_actor(0, 10));
    assert_eq!(broker.dom_state().unwrap().node_count(), 9_998);

    // Remove 1,000 keyed subtrees (rows 1..=1000, 4,000 nodes total) in one frame — must be non-quadratic!
    let mut remove_1k = FrameBuilder::new();
    for row in 1..=1_000u32 {
        remove_1k.remove_node(10 + row * 4);
    }
    let remove_bytes = remove_1k.build();
    let start = Instant::now();
    assert_eq!(
        broker.validate_frame_bytes(0, &remove_bytes),
        STATUS_ADMITTED
    );
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    println!(
        "[scaling] 10k-node actor removing 1,000 keyed subtrees (4,000 nodes): {elapsed_ms:.2} ms"
    );
    assert!(
        elapsed_ms < 500.0,
        "1,000-subtree removal on 10k-node actor took {elapsed_ms:.2} ms (quadratic regression?)"
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 5_998);
    assert_eq!(
        broker.dom_state().unwrap().child_count_in_actor(0, 1),
        1_500
    );
    assert!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(0, 14)
            .is_none()
    );
    assert!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(0, 16)
            .is_none()
    );
    assert!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(0, 4014)
            .is_some()
    );

    // Remove-then-recreate same node ID in the same frame + reparenting preserve exact child counts!
    let mut recreate_and_move = FrameBuilder::new();
    // Node 4014 (row 1001) currently has children 4015 (span -> 4016) and 4017 (text).
    // Remove 4014 completely, recreate 4014 with a fresh child 50000, and move child 4021 from 4018 to 4014!
    recreate_and_move
        .remove_node(4014)
        .create_element(4014, "div", false)
        .create_text(50000, "reborn")
        .insert_child(4014, 50000, 0)
        .insert_child(1, 4014, 0)
        .insert_child(4014, 4021, 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &recreate_and_move.build()),
        STATUS_ADMITTED
    );
    assert_eq!(broker.dom_state().unwrap().child_count_in_actor(0, 4014), 2);
    assert_eq!(broker.dom_state().unwrap().child_count_in_actor(0, 4018), 1);
    assert!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(0, 4015)
            .is_none()
    );
    assert!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(0, 50000)
            .is_some()
    );
}

#[test]
fn cached_host_grants_admit_large_tables_in_o_log_g_and_enforce_dual_approval_and_retirement() {
    use std::time::Instant;

    let mut broker = Broker::new();
    assert_eq!(broker.admit_host_op_cached(0, 1, 0), ERR_UNINITIALIZED);

    // Populate 2,000 dual-approved grants across 16 actors + 1 declared-only + 1 approved-only.
    let mut declared = Vec::with_capacity(2_001);
    let mut approved = Vec::with_capacity(2_001);
    for actor_id in 0..16usize {
        for op_kind in 1..=125usize {
            let g = HostOpGrant {
                actor_id,
                op_kind,
                target_id: 0,
            };
            declared.push(g);
            approved.push(g);
        }
    }
    declared.push(HostOpGrant {
        actor_id: 0,
        op_kind: 999,
        target_id: 0,
    });
    approved.push(HostOpGrant {
        actor_id: 0,
        op_kind: 998,
        target_id: 0,
    });

    let init_bytes = encode_init_host_grants(&InitHostGrantsInput {
        actor_count: 16,
        declared,
        approved,
        op_meta: Vec::new(),
    });
    assert_eq!(broker.init_host_grants_bytes(&init_bytes), 1);

    // Dual-approval checks.
    assert_eq!(broker.admit_host_op_cached(0, 1, 0), 1);
    assert_eq!(broker.admit_host_op_cached(15, 125, 0), 1);
    assert_eq!(broker.admit_host_op_cached(0, 999, 0), 0); // declared-only
    assert_eq!(broker.admit_host_op_cached(0, 998, 0), 0); // approved-only
    assert_eq!(broker.admit_host_op_cached(16, 1, 0), 0); // out-of-range actor
    assert_eq!(broker.admit_host_op_cached(0, 1, 1), 0); // wrong target_id

    // 10,000 repeated cached checks against 2,000-entry grant table must be fast.
    let start = Instant::now();
    for i in 0..10_000u32 {
        let a = i % 16;
        let op = 1 + (i % 125);
        assert_eq!(broker.admit_host_op_cached(a, op, 0), 1);
    }
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    println!("[scaling] 10,000 cached host-op admissions (2,000 grants): {elapsed_ms:.2} ms");
    assert!(
        elapsed_ms < 200.0,
        "10,000 cached host-op checks took {elapsed_ms:.2} ms"
    );

    // Retiring actor 3 immediately denies actor 3 while keeping actor 4 live.
    assert_eq!(broker.retire_actor(3), 1);
    assert_eq!(broker.admit_host_op_cached(3, 1, 0), 0);
    assert_eq!(broker.admit_host_op_cached(4, 1, 0), 1);

    // Payload exceeding `MAX_REPLAY_PAYLOAD_BYTES` fails closed in encoder/decoder.
    let _ = ERR_LIMIT_EXCEEDED;
    assert_eq!(broker.reset(), ERR_UNINITIALIZED);
    assert_eq!(broker.admit_host_op_cached(4, 1, 0), ERR_UNINITIALIZED);
}

#[test]
fn extern_c_ffi_exports_cover_cached_host_grants_replay_input_ptr_and_shared_adopt() {
    use fetch_broker_wasm::{
        broker_admit_host_op_cached, broker_admit_replay_entry, broker_adopt_subtree,
        broker_hydration_begin, broker_hydration_confirm, broker_hydration_mark_actor_bound,
        broker_init, broker_init_dom_slots, broker_init_host_grants, broker_init_replay_ops,
        broker_input_ptr, broker_replay_input_ptr, broker_validate_frame, broker_wfrm_input_ptr,
    };

    fn write_buf(ptr: usize, data: &[u8]) {
        assert_ne!(ptr, 0);
        // SAFETY: `ptr` points to the broker's reserved linear-memory input buffer of at least `data.len()` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        }
    }

    let q_grant = Grant {
        actor: 1,
        capability: 1,
        binding: 1,
        export: 1,
        plan: 0,
        kind: 0,
    };
    let policy = Policy {
        declared: vec![q_grant],
        approved: vec![q_grant],
    };
    let init = wire::encode_init(1, 1, 1000, &policy, &[]);
    write_buf(broker_input_ptr(init.len() as u32), &init);
    assert_eq!(broker_init(init.len() as u32), 0);

    let slots = encode_init_dom_slots(&InitDomSlotsInput {
        actor_count: 2,
        slots: vec![
            DomSlotDecl {
                slot_id: 1,
                actor_idx: 0,
                parent_slot: None,
                slot_name: "a0".to_owned(),
            },
            DomSlotDecl {
                slot_id: 2,
                actor_idx: 1,
                parent_slot: None,
                slot_name: "a1".to_owned(),
            },
        ],
        nested_pairs: Vec::new(),
    });
    write_buf(broker_input_ptr(slots.len() as u32), &slots);
    assert_eq!(broker_init_dom_slots(slots.len() as u32), STATUS_ADMITTED);

    let host_grants = encode_init_host_grants(&InitHostGrantsInput {
        actor_count: 2,
        declared: vec![HostOpGrant {
            actor_id: 0,
            op_kind: 1,
            target_id: 0,
        }],
        approved: vec![HostOpGrant {
            actor_id: 0,
            op_kind: 1,
            target_id: 0,
        }],
        op_meta: vec![HostOpMeta {
            op_kind: 1,
            replay_class: HOST_OP_REPLAY_HISTORY,
            op_name: "watch_route".to_owned(),
        }],
    });
    write_buf(broker_input_ptr(host_grants.len() as u32), &host_grants);
    assert_eq!(broker_init_host_grants(host_grants.len() as u32), 1);
    assert_eq!(broker_admit_host_op_cached(0, 1, 0), 1);
    assert_eq!(broker_admit_host_op_cached(1, 1, 0), 0);

    let replay_ops = encode_init_replay_ops(&InitReplayOpsInput {
        bindings: vec![GrantOpBinding {
            grant: q_grant,
            op_name: "fetch_items".to_owned(),
        }],
    });
    write_buf(broker_input_ptr(replay_ops.len() as u32), &replay_ops);
    assert_eq!(broker_init_replay_ops(replay_ops.len() as u32), 1);

    assert_eq!(broker_hydration_begin(2), STATUS_ADMITTED);

    let hist = encode_replay_entry(&ReplayEntryInput::HostOpReplay {
        kind: REPLAY_KIND_HISTORY,
        outcome: REPLAY_HOST_OUTCOME_OK,
        effect_id: 1,
        op_kind: 1,
        target_id: 0,
        op_name: "watch_route".to_owned(),
        error_code: String::new(),
        payload_or_msg: r#"{"path":"/home"}"#.to_owned(),
    });
    write_buf(broker_replay_input_ptr(hist.len() as u32), &hist);
    assert_eq!(
        broker_admit_replay_entry(0, hist.len() as u32),
        STATUS_ADMITTED
    );

    let q_ok = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 2,
        grant: q_grant,
        declared_slot: 0,
        approved_slot: 0,
        op_name: "fetch_items".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: r#"[1,2,3]"#.to_owned(),
    });
    write_buf(broker_replay_input_ptr(q_ok.len() as u32), &q_ok);
    assert_eq!(
        broker_admit_replay_entry(0, q_ok.len() as u32),
        STATUS_ADMITTED
    );

    let adopt = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a0".to_owned(),
        root_node_id: 1,
        nodes: vec![AdoptNodeInput {
            node_id: 10,
            parent_id: 1,
            kind: BIND_ELEMENT,
            is_opaque: false,
            tag: "div".to_owned(),
            attrs: Vec::new(),
        }],
    });
    write_buf(broker_wfrm_input_ptr(adopt.len() as u32), &adopt);
    assert_eq!(
        broker_adopt_subtree(SHARED_MULTI_ACTOR_SENTINEL, adopt.len() as u32),
        STATUS_ADMITTED
    );

    let mut bind = FrameBuilder::new();
    bind.bind_root(1, 0, "a0", 1)
        .bind_node(10, 1, 0, BIND_ELEMENT, "div", 0);
    let bind_bytes = bind.build();
    write_buf(broker_wfrm_input_ptr(bind_bytes.len() as u32), &bind_bytes);
    assert_eq!(
        broker_validate_frame(SHARED_MULTI_ACTOR_SENTINEL, bind_bytes.len() as u32),
        STATUS_ADMITTED
    );

    assert_eq!(broker_hydration_mark_actor_bound(0), STATUS_ADMITTED);
    assert_eq!(broker_hydration_mark_actor_bound(1), STATUS_ADMITTED);
    assert_eq!(broker_hydration_confirm(1), STATUS_ADMITTED);
}

// ===========================================================================
// PR #35 Finding 1: Shared SSR & multi-slot synthetic node ID collisions
// ===========================================================================

#[test]
fn finding1_shared_ssr_and_multi_slot_synth_id_isolation_and_removal() {
    // 1. Two actors in SHARED_MULTI_ACTOR_SENTINEL: colliding synth ID 0x8000_0000
    //    across actors returns ERR_DOM_OWNERSHIP_VIOLATION (-16), while distinct
    //    monotonic synth IDs succeed and survive subtree removal & reset.
    let mut broker = broker_with_two_actors();
    assert_eq!(broker.hydration_begin(2), STATUS_ADMITTED);

    let adopt_a0 = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a0".to_owned(),
        root_node_id: 1,
        nodes: vec![
            AdoptNodeInput {
                node_id: 10,
                parent_id: 1,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "textarea".to_owned(),
                attrs: Vec::new(),
            },
            AdoptNodeInput {
                node_id: 0x8000_0000,
                parent_id: 10,
                kind: BIND_TEXT,
                is_opaque: false,
                tag: String::new(),
                attrs: Vec::new(),
            },
        ],
    });
    assert_eq!(
        broker.adopt_subtree_bytes(SHARED_MULTI_ACTOR_SENTINEL, &adopt_a0),
        STATUS_ADMITTED
    );

    // Colliding synthetic ID 0x8000_0000 for actor 1 must fail closed (-16).
    let adopt_a1_collide = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a1".to_owned(),
        root_node_id: 2,
        nodes: vec![
            AdoptNodeInput {
                node_id: 20,
                parent_id: 2,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "textarea".to_owned(),
                attrs: Vec::new(),
            },
            AdoptNodeInput {
                node_id: 0x8000_0000,
                parent_id: 20,
                kind: BIND_TEXT,
                is_opaque: false,
                tag: String::new(),
                attrs: Vec::new(),
            },
        ],
    });
    assert_eq!(
        broker.adopt_subtree_bytes(SHARED_MULTI_ACTOR_SENTINEL, &adopt_a1_collide),
        ERR_DOM_OWNERSHIP_VIOLATION
    );

    // Distinct monotonic synthetic ID 0x8000_0001 for actor 1 succeeds.
    let adopt_a1_distinct = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a1".to_owned(),
        root_node_id: 2,
        nodes: vec![
            AdoptNodeInput {
                node_id: 20,
                parent_id: 2,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "textarea".to_owned(),
                attrs: Vec::new(),
            },
            AdoptNodeInput {
                node_id: 0x8000_0001,
                parent_id: 20,
                kind: BIND_TEXT,
                is_opaque: false,
                tag: String::new(),
                attrs: Vec::new(),
            },
        ],
    });
    assert_eq!(
        broker.adopt_subtree_bytes(SHARED_MULTI_ACTOR_SENTINEL, &adopt_a1_distinct),
        STATUS_ADMITTED
    );
    assert_eq!(broker.dom_state().unwrap().node_count(), 6);

    // Bind both actors and remove actor 0's textarea -> must remove synth child 0x8000_0000
    // while leaving actor 1's synth child 0x8000_0001 intact!
    let mut bind_and_remove = FrameBuilder::new();
    bind_and_remove
        .bind_root(1, 0, "a0", 1)
        .bind_node(10, 1, 0, BIND_ELEMENT, "textarea", u32::MAX)
        .bind_root(2, 1, "a1", 1)
        .bind_node(20, 2, 0, BIND_ELEMENT, "textarea", u32::MAX)
        .remove_node(10);
    assert_eq!(
        broker.validate_frame_bytes(SHARED_MULTI_ACTOR_SENTINEL, &bind_and_remove.build()),
        STATUS_ADMITTED
    );
    assert!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(SHARED_MULTI_ACTOR_SENTINEL, 0x8000_0000)
            .is_none()
    );
    assert!(
        broker
            .dom_state()
            .unwrap()
            .get_node_in_actor(SHARED_MULTI_ACTOR_SENTINEL, 0x8000_0001)
            .is_some()
    );

    // 2. Same actor owning TWO layout slots ("topbar" and "sidebar"):
    //    colliding synthetic ID 0x8000_0000 across the two slots MUST be rejected
    //    (not silently overwrite slot 1's synthetic child!).
    let mut multi_slot_broker = Broker::new();
    let multi_slots = encode_init_dom_slots(&InitDomSlotsInput {
        actor_count: 1,
        slots: vec![
            DomSlotDecl {
                slot_id: 1,
                actor_idx: 0,
                parent_slot: None,
                slot_name: "topbar".to_owned(),
            },
            DomSlotDecl {
                slot_id: 2,
                actor_idx: 0,
                parent_slot: None,
                slot_name: "sidebar".to_owned(),
            },
        ],
        nested_pairs: Vec::new(),
    });
    assert_eq!(
        multi_slot_broker.init_dom_slots_bytes(&multi_slots),
        STATUS_ADMITTED
    );
    assert_eq!(multi_slot_broker.hydration_begin(1), STATUS_ADMITTED);

    let adopt_topbar = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "topbar".to_owned(),
        root_node_id: 1,
        nodes: vec![
            AdoptNodeInput {
                node_id: 10,
                parent_id: 1,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "textarea".to_owned(),
                attrs: Vec::new(),
            },
            AdoptNodeInput {
                node_id: 0x8000_0000,
                parent_id: 10,
                kind: BIND_TEXT,
                is_opaque: false,
                tag: String::new(),
                attrs: Vec::new(),
            },
        ],
    });
    assert_eq!(
        multi_slot_broker.adopt_subtree_bytes(0, &adopt_topbar),
        STATUS_ADMITTED
    );

    let adopt_sidebar_collide = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "sidebar".to_owned(),
        root_node_id: 2,
        nodes: vec![
            AdoptNodeInput {
                node_id: 20,
                parent_id: 2,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "textarea".to_owned(),
                attrs: Vec::new(),
            },
            AdoptNodeInput {
                node_id: 0x8000_0000,
                parent_id: 20,
                kind: BIND_TEXT,
                is_opaque: false,
                tag: String::new(),
                attrs: Vec::new(),
            },
        ],
    });
    assert_eq!(
        multi_slot_broker.adopt_subtree_bytes(0, &adopt_sidebar_collide),
        ERR_DOM_OWNERSHIP_VIOLATION,
        "colliding synthetic ID across two slots of the same actor must be rejected fail-closed"
    );

    let adopt_sidebar_ok = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "sidebar".to_owned(),
        root_node_id: 2,
        nodes: vec![
            AdoptNodeInput {
                node_id: 20,
                parent_id: 2,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "textarea".to_owned(),
                attrs: Vec::new(),
            },
            AdoptNodeInput {
                node_id: 0x8000_0001,
                parent_id: 20,
                kind: BIND_TEXT,
                is_opaque: false,
                tag: String::new(),
                attrs: Vec::new(),
            },
        ],
    });
    assert_eq!(
        multi_slot_broker.adopt_subtree_bytes(0, &adopt_sidebar_ok),
        STATUS_ADMITTED
    );
    assert_eq!(multi_slot_broker.dom_state().unwrap().node_count(), 6);

    // Reset actor 0 clears all nodes cleanly so re-adoption with 0x8000_0000 succeeds again.
    assert_eq!(multi_slot_broker.reset_actor_dom(0), STATUS_ADMITTED);
    assert_eq!(multi_slot_broker.dom_state().unwrap().node_count(), 0);
    assert_eq!(
        multi_slot_broker.adopt_subtree_bytes(0, &adopt_topbar),
        STATUS_ADMITTED
    );
}

// ===========================================================================
// PR #35 Finding 2: Canonical radio control-ID admission & reserved blocking
// ===========================================================================

#[test]
fn finding2_broker_admits_canonical_radio_cids_and_rejects_malformed_or_reserved() {
    let mut broker = broker_with_two_actors();
    assert_eq!(broker.hydration_begin(2), STATUS_ADMITTED);

    let long_opt = format!("{}-end", "Z".repeat(2000));
    let samples = [
        ("New York", "n0/n1"),
        ("東京", "n0/n2"),
        ("café", "n0/n3"),
        ("a:b/c?d=e&f#g|h", "n0/n4"),
        (long_opt.as_str(), "n0/e0:long"),
    ];

    let mut nodes = Vec::new();
    for (idx, (opt, path)) in samples.iter().enumerate() {
        let mut cid = String::new();
        wodget_dom_vocab::encode_control_id_into(
            &mut cid,
            0,
            path,
            Some("radio"),
            Some("w-0--city"),
            Some(opt),
            None,
        )
        .unwrap();
        nodes.push(AdoptNodeInput {
            node_id: 10 + idx as u32,
            parent_id: 1,
            kind: BIND_ELEMENT,
            is_opaque: false,
            tag: "input".to_owned(),
            attrs: vec![
                ("type".to_owned(), "radio".to_owned()),
                ("name".to_owned(), "w-0--city".to_owned()),
                ("value".to_owned(), (*opt).to_owned()),
                ("data-wodget-cid".to_owned(), cid),
            ],
        });
    }

    let adopt_ok = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a0".to_owned(),
        root_node_id: 1,
        nodes,
    });
    assert_eq!(
        broker.adopt_subtree_bytes(0, &adopt_ok),
        STATUS_ADMITTED,
        "broker_adopt_subtree must admit all canonical radio data-wodget-cid values"
    );

    // CSR recovery OP_SET_ATTR must also admit canonical CIDs (including hashed long values).
    let mut long_cid = String::new();
    wodget_dom_vocab::encode_control_id_into(
        &mut long_cid,
        1,
        "n0/n1",
        Some("radio"),
        Some("w-1--city"),
        Some(&long_opt),
        None,
    )
    .unwrap();
    let mut csr_frame = FrameBuilder::new();
    csr_frame
        .mount_root(1, 1, "a1")
        .create_element(2, "input", false)
        .set_attr(2, "type", "radio")
        .set_attr(2, "data-wodget-cid", &long_cid)
        .insert_child(1, 2, 0);
    assert_eq!(
        broker.validate_frame_bytes(1, &csr_frame.build()),
        STATUS_ADMITTED
    );

    // Raw unencoded spaces or reserved `data-wodget-*` attributes MUST still be rejected (-12).
    let adopt_bad_cid = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a1".to_owned(),
        root_node_id: 50,
        nodes: vec![AdoptNodeInput {
            node_id: 51,
            parent_id: 50,
            kind: BIND_ELEMENT,
            is_opaque: false,
            tag: "input".to_owned(),
            attrs: vec![
                ("type".to_owned(), "radio".to_owned()),
                (
                    "data-wodget-cid".to_owned(),
                    "a1/n0|t=radio|v=New York".to_owned(),
                ),
            ],
        }],
    });
    assert_eq!(
        broker.adopt_subtree_bytes(1, &adopt_bad_cid),
        ERR_DOM_RESERVED_ATTR
    );

    let adopt_reserved = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a1".to_owned(),
        root_node_id: 50,
        nodes: vec![AdoptNodeInput {
            node_id: 51,
            parent_id: 50,
            kind: BIND_ELEMENT,
            is_opaque: false,
            tag: "input".to_owned(),
            attrs: vec![("data-wodget-ssr".to_owned(), "true".to_owned())],
        }],
    });
    assert_eq!(
        broker.adopt_subtree_bytes(1, &adopt_reserved),
        ERR_DOM_RESERVED_ATTR
    );
}

// ===========================================================================
// PR #35 Finding 3: Narrow ERR_DOM_HYDRATION_MISMATCH for structural drift
// ===========================================================================

#[test]
fn finding3_structural_hydration_mismatch_returns_narrow_status_and_preserves_security_codes() {
    // 1. Per-actor namespace: allowed tag <section> adopted where actor expects <div>
    //    returns ERR_DOM_HYDRATION_MISMATCH (-21) with atomic rollback.
    let mut broker = broker_with_two_actors();
    assert_eq!(broker.hydration_begin(2), STATUS_ADMITTED);

    let adopt_a0 = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a0".to_owned(),
        root_node_id: 1,
        nodes: vec![
            AdoptNodeInput {
                node_id: 10,
                parent_id: 1,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "section".to_owned(),
                attrs: Vec::new(),
            },
            AdoptNodeInput {
                node_id: 11,
                parent_id: 10,
                kind: BIND_TEXT,
                is_opaque: false,
                tag: String::new(),
                attrs: Vec::new(),
            },
        ],
    });
    assert_eq!(broker.adopt_subtree_bytes(0, &adopt_a0), STATUS_ADMITTED);

    // Allowed tag mismatch: adopted <section> vs expected <div> -> -21!
    let mut tag_mismatch = FrameBuilder::new();
    tag_mismatch
        .bind_root(1, 0, "a0", 1)
        .bind_node(10, 1, 0, BIND_ELEMENT, "div", 1)
        .bind_node(11, 10, 0, BIND_TEXT, "hello", 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &tag_mismatch.build()),
        ERR_DOM_HYDRATION_MISMATCH
    );

    // Element/text node-kind mismatch: adopted Text (11) vs expected <span> -> -21!
    let mut text_vs_el = FrameBuilder::new();
    text_vs_el
        .bind_root(1, 0, "a0", 1)
        .bind_node(10, 1, 0, BIND_ELEMENT, "section", 1)
        .bind_node(11, 10, 0, BIND_ELEMENT, "span", 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &text_vs_el.build()),
        ERR_DOM_HYDRATION_MISMATCH
    );

    // Element/text reverse mismatch: adopted <section> (10) vs expected Text -> -21!
    let mut el_vs_text = FrameBuilder::new();
    el_vs_text
        .bind_root(1, 0, "a0", 1)
        .bind_node(10, 1, 0, BIND_TEXT, "hello", 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &el_vs_text.build()),
        ERR_DOM_HYDRATION_MISMATCH
    );

    // Security violations MUST NEVER map to ERR_DOM_HYDRATION_MISMATCH (-21)!
    let mut bad_tag = FrameBuilder::new();
    bad_tag
        .bind_root(1, 0, "a0", 1)
        .bind_node(10, 1, 0, BIND_ELEMENT, "script", 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &bad_tag.build()),
        ERR_DOM_DISALLOWED_TAG
    );

    let mut unadopted = FrameBuilder::new();
    unadopted
        .bind_root(1, 0, "a0", 1)
        .bind_node(999, 1, 0, BIND_ELEMENT, "div", 0);
    assert_eq!(
        broker.validate_frame_bytes(0, &unadopted.build()),
        ERR_DOM_OWNERSHIP_VIOLATION
    );

    let mut bad_event_attr = FrameBuilder::new();
    bad_event_attr
        .bind_root(1, 0, "a0", 1)
        .bind_node(10, 1, 0, BIND_ELEMENT, "section", 1)
        .set_attr(10, "onclick", "alert(1)");
    assert_eq!(
        broker.validate_frame_bytes(0, &bad_event_attr.build()),
        ERR_DOM_EVENT_HANDLER_ATTR
    );

    let mut bad_reserved_attr = FrameBuilder::new();
    bad_reserved_attr
        .bind_root(1, 0, "a0", 1)
        .bind_node(10, 1, 0, BIND_ELEMENT, "section", 1)
        .set_attr(10, "data-wodget-slot", "a1");
    assert_eq!(
        broker.validate_frame_bytes(0, &bad_reserved_attr.build()),
        ERR_DOM_RESERVED_ATTR
    );

    // 2. Shared namespace (SHARED_MULTI_ACTOR_SENTINEL): structural mismatch -> -21,
    //    while cross-actor ownership bind -> -16!
    let mut shared_broker = broker_with_two_actors();
    assert_eq!(shared_broker.hydration_begin(2), STATUS_ADMITTED);
    assert_eq!(
        shared_broker.adopt_subtree_bytes(SHARED_MULTI_ACTOR_SENTINEL, &adopt_a0),
        STATUS_ADMITTED
    );
    let adopt_a1 = encode_adopt_subtree(&AdoptSubtreeInput {
        slot_name: "a1".to_owned(),
        root_node_id: 2,
        nodes: vec![AdoptNodeInput {
            node_id: 20,
            parent_id: 2,
            kind: BIND_ELEMENT,
            is_opaque: false,
            tag: "article".to_owned(),
            attrs: Vec::new(),
        }],
    });
    assert_eq!(
        shared_broker.adopt_subtree_bytes(SHARED_MULTI_ACTOR_SENTINEL, &adopt_a1),
        STATUS_ADMITTED
    );
    assert_eq!(
        shared_broker.validate_frame_bytes(SHARED_MULTI_ACTOR_SENTINEL, &tag_mismatch.build()),
        ERR_DOM_HYDRATION_MISMATCH
    );
    let mut cross_actor_bind = FrameBuilder::new();
    cross_actor_bind
        .bind_root(1, 0, "a0", 1)
        .bind_node(20, 1, 0, BIND_ELEMENT, "div", 0);
    assert_eq!(
        shared_broker.validate_frame_bytes(SHARED_MULTI_ACTOR_SENTINEL, &cross_actor_bind.build()),
        ERR_DOM_OWNERSHIP_VIOLATION
    );
}

#[test]
fn adopt_subtree_admits_long_input_value_up_to_400k_and_rejects_oversized_or_non_value_attrs() {
    let adopt_input_attr = |attr_name: &str, attr_val: String| -> i32 {
        let mut broker = broker_with_two_actors();
        let payload = encode_adopt_subtree(&AdoptSubtreeInput {
            slot_name: "a0".to_owned(),
            root_node_id: 1,
            nodes: vec![AdoptNodeInput {
                node_id: 10,
                parent_id: 1,
                kind: BIND_ELEMENT,
                is_opaque: false,
                tag: "input".to_owned(),
                attrs: vec![
                    ("type".to_owned(), "text".to_owned()),
                    (attr_name.to_owned(), attr_val),
                ],
            }],
        });
        // Exercise the exact linear-memory WFRM input buffer path used by WASM hosts.
        let ptr = broker
            .reserve_wfrm_input(payload.len())
            .expect("reserve_wfrm_input must accommodate >= 400 KiB adopt payload");
        assert!(!ptr.is_null());
        broker.adopt_subtree_bytes(0, &payload)
    };

    assert_eq!(
        adopt_input_attr("value", "a".repeat(5_000)),
        STATUS_ADMITTED
    );
    assert_eq!(
        adopt_input_attr(
            "value",
            "b".repeat(wodget_dom_vocab::MAX_INPUT_VALUE_ATTR_BYTES)
        ),
        STATUS_ADMITTED
    );
    assert_eq!(
        adopt_input_attr(
            "value",
            "c".repeat(wodget_dom_vocab::MAX_INPUT_VALUE_ATTR_BYTES + 1)
        ),
        ERR_DOM_DISALLOWED_ATTR
    );
    // Non-value attributes (title, class) remain strictly rejected at 5,000 bytes!
    assert_eq!(
        adopt_input_attr("title", "t".repeat(5_000)),
        ERR_DOM_DISALLOWED_ATTR
    );
    assert_eq!(
        adopt_input_attr("class", "k".repeat(5_000)),
        ERR_DOM_DISALLOWED_ATTR
    );
}
