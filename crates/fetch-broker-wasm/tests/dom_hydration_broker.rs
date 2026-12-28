//! Native tests for the stateful per-frame `WFRM` patch broker, opaque
//! `OP_SYNC_HOST` protection, SSR `adopt` verification, `HydrationGate`
//! state machine, and broker-mediated SSR replay admission.

use actor_broker_checked::relay::{RELAY_KIND_STORE, RelayEdge, StoreReadGrant, StoreWriteGrant};
use fetch_boundary_checked::{
    authority::{Atom, Handle},
    effect_plan::{Grant, Policy},
};
use fetch_broker_wasm::{
    Broker, DOM_VOCAB_ABI_VERSION, WFRM_BROKER_ABI_VERSION,
    dom_broker::{
        AdoptNodeInput, AdoptSubtreeInput, BIND_ELEMENT, BIND_SVG, BIND_TEXT, DomSlotDecl,
        EFFECT_FETCH, ERR_BAD_MAGIC, ERR_DOM_DECOY_SLOT, ERR_DOM_DISALLOWED_ATTR,
        ERR_DOM_DISALLOWED_TAG, ERR_DOM_EVENT_HANDLER_ATTR, ERR_DOM_OPAQUE_HOST_VIOLATION,
        ERR_DOM_OWNERSHIP_VIOLATION, ERR_DOM_RESERVED_ATTR, ERR_DOM_UNSAFE_STYLE,
        ERR_DOM_UNSAFE_URL, ERR_DOM_VOID_CHILD, InitDomSlotsInput, OP_BIND_NODE, OP_BIND_ROOT,
        OP_CREATE_ELEMENT, OP_CREATE_TEXT, OP_INSERT_CHILD, OP_MOUNT_ROOT, OP_MOUNT_SLOT_ROOT,
        OP_REMOVE_ATTR, OP_REMOVE_NODE, OP_SET_ATTR, OP_SET_EVENT_LISTENER, OP_SET_PROP,
        OP_SET_TEXT, OP_SYNC_DIALOG, OP_SYNC_HOST, STATUS_ADMITTED, WFRM_MAGIC,
        encode_adopt_subtree, encode_init_dom_slots,
    },
    hydration::{
        ERR_HYDRATION_INCOMPLETE_BIND, ERR_HYDRATION_WRONG_STATE, ERR_REPLAY_DATA_CONFINEMENT,
        ERR_REPLAY_INVALID_ENTRY, ERR_REPLAY_NON_QUERY, ERR_REPLAY_UNAUTHORIZED_GRANT,
        ERR_REPLAY_UNAUTHORIZED_STORE, HYDRATION_STATE_AWAITING_CONFIRM, HYDRATION_STATE_FAILED,
        HYDRATION_STATE_HYDRATING, HYDRATION_STATE_LIVE, HYDRATION_STATE_UNINITIALIZED,
        REPLAY_KIND_ERROR, REPLAY_KIND_OK, REPLAY_KIND_TAGGED, ReplayEntryInput,
        encode_replay_entry,
    },
    unified::{InitRelaysInput, encode_init_relays},
    wire,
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

fn broker_with_two_actors() -> Broker {
    let mut broker = Broker::new();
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
    assert_eq!(broker.init_dom_slots_bytes(&slots), STATUS_ADMITTED);
    broker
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

    // 4. Unmounting opaque host container itself via `OP_REMOVE_NODE` IS allowed and cleans up opaque set!
    let mut unmount_host = FrameBuilder::new();
    unmount_host.remove_node(1024);
    assert_eq!(
        broker.validate_frame_bytes(0, &unmount_host.build()),
        STATUS_ADMITTED
    );
    assert!(!broker.dom_state().unwrap().is_opaque_host(1024));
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
    let query_grant_a0 = Grant {
        actor: 1, // 1-based grant actor ID for actor_idx 0
        capability: 1,
        binding: 1,
        export: 1,
        plan: 0,
        kind: 0, // Query
    };
    let mutation_grant_a0 = Grant {
        actor: 1,
        capability: 2,
        binding: 1,
        export: 2,
        plan: 1,
        kind: 1, // Mutation — MUST be denied in replay!
    };
    let query_grant_a1 = Grant {
        actor: 2, // actor_idx 1
        capability: 3,
        binding: 1,
        export: 3,
        plan: 2,
        kind: 0,
    };
    let policy = Policy {
        declared: vec![query_grant_a0, mutation_grant_a0, query_grant_a1],
        approved: vec![query_grant_a0, mutation_grant_a0, query_grant_a1],
    };

    let mut broker = Broker::new();
    assert_eq!(broker.hydration_state(), HYDRATION_STATE_UNINITIALIZED);
    assert_eq!(broker.hydration_is_live(), 0);

    let init = wire::encode_init(1, 1, 10_000, &policy, &[]);
    assert_eq!(broker.init_bytes(&init), 0);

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
        grant: query_grant_a0,
        declared_slot: 0,
        approved_slot: 0,
        data_limit: 16,
        payload_atoms: vec![Atom::Data, Atom::Data],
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
    let tagged_replay = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_TAGGED,
        effect_id: 2,
        grant: query_grant_a0,
        declared_slot: 0,
        approved_slot: 0,
        data_limit: 16,
        payload_atoms: vec![Atom::Data],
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
        grant: query_grant_a0,
        declared_slot: 0,
        approved_slot: 0,
        data_limit: 16,
        payload_atoms: vec![Atom::Data],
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
        declared_slot: 1,
        approved_slot: 1,
        data_limit: 16,
        payload_atoms: vec![Atom::Data],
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
        declared_slot: 2,
        approved_slot: 2,
        data_limit: 16,
        payload_atoms: vec![Atom::Data],
        op_name: "secret_query".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &cross_grant),
        ERR_REPLAY_UNAUTHORIZED_GRANT
    );

    // 4. Non-data callable atom in replay payload rejected (`broker_check_data`).
    let bad_atoms = encode_replay_entry(&ReplayEntryInput::QueryResponse {
        kind: REPLAY_KIND_OK,
        effect_id: 6,
        grant: query_grant_a0,
        declared_slot: 0,
        approved_slot: 0,
        data_limit: 16,
        payload_atoms: vec![Atom::Data, Atom::Callable(Handle::NativeFetch)],
        op_name: "list_items".to_owned(),
        variant_or_code: String::new(),
        payload_or_msg: "{}".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &bad_atoms),
        ERR_REPLAY_DATA_CONFINEMENT
    );

    // 5. Authorized `store_update` replay for actor 0 (store 10) succeeds; unauthorized actor 1 denied.
    let store_replay_ok = encode_replay_entry(&ReplayEntryInput::StoreUpdate {
        store_id: 10,
        relay_seq: 1,
        data_limit: 16,
        payload_atoms: vec![Atom::Data],
        store_name: "selection".to_owned(),
        field_name: "id".to_owned(),
        value_json: "42".to_owned(),
    });
    assert_eq!(
        broker.admit_replay_entry_bytes(0, &store_replay_ok),
        STATUS_ADMITTED
    );
    assert_eq!(
        broker.admit_replay_entry_bytes(1, &store_replay_ok),
        ERR_REPLAY_UNAUTHORIZED_STORE
    );
    // Zero `relay_seq` rejected.
    let bad_seq = encode_replay_entry(&ReplayEntryInput::StoreUpdate {
        store_id: 10,
        relay_seq: 0,
        data_limit: 16,
        payload_atoms: vec![Atom::Data],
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
