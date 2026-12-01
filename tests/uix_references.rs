use std::collections::BTreeSet;
use wodget::render::references::{
    Alias, Attachment, Error, FocusDecision, Handle, Kind, NodeId, Registry, RelationshipKind,
};

fn attached(reference: Handle, node: u64) -> Attachment {
    Attachment {
        reference,
        node: NodeId(node),
        kinds: BTreeSet::from([reference.kind()]),
        visible: true,
        enabled: true,
        composite: None,
        modal: None,
    }
}
fn commit(registry: &mut Registry, attachments: &[Attachment], aliases: &[Alias]) {
    let candidate = registry
        .prepare(attachments, aliases, &BTreeSet::new())
        .unwrap();
    registry.commit(candidate).unwrap();
}
fn applied(node: u64) -> FocusDecision {
    FocusDecision::Apply {
        node: NodeId(node),
        prevent_scroll: true,
    }
}

#[test]
fn reference_kinds_have_only_the_documented_weakening_edges() {
    let kinds = [
        Kind::Element,
        Kind::Focusable,
        Kind::Labelable,
        Kind::TextInput,
        Kind::ScrollContainer,
        Kind::Popup,
        Kind::Option,
        Kind::GridCell,
        Kind::Editor,
    ];
    let mut registry = Registry::new(1);
    for actual in kinds {
        let h = registry.declare(0, actual, None).unwrap();
        for expected in kinds {
            let allowed = actual == expected
                || expected == Kind::Element
                || actual == Kind::TextInput
                    && matches!(expected, Kind::Focusable | Kind::Labelable);
            assert_eq!(
                h.weaken(expected).is_ok(),
                allowed,
                "{actual:?} -> {expected:?}"
            );
        }
    }
    let input = registry.declare(0, Kind::TextInput, None).unwrap();
    let element = input.weaken(Kind::Element).unwrap();
    assert_eq!(element.weaken(Kind::TextInput), Err(Error::Kind));
    assert_eq!(
        registry.focus_ticket(element, true).unwrap_err(),
        Error::Kind
    );
}

#[test]
fn candidates_are_atomic_and_cannot_be_committed_after_another_change() {
    let mut r = Registry::new(1);
    let h = r.declare(0, Kind::TextInput, None).unwrap();
    let a = attached(h, 1);
    commit(&mut r, std::slice::from_ref(&a), &[]);
    let ticket = r.focus_ticket(h, true).unwrap();
    assert_eq!(
        r.prepare(&[a.clone(), attached(h, 2)], &[], &BTreeSet::new())
            .unwrap_err(),
        Error::DuplicateAttachment
    );
    assert_eq!(r.focus(ticket, None), Ok(applied(1)));
    let first = r.prepare(&[attached(h, 2)], &[], &BTreeSet::new()).unwrap();
    let second = r.prepare(&[attached(h, 3)], &[], &BTreeSet::new()).unwrap();
    assert_eq!(
        r.focus(ticket, None),
        Ok(applied(1)),
        "preparation has no effect"
    );
    r.commit(first).unwrap();
    assert_eq!(r.commit(second), Err(Error::StaleCandidate));
    assert_eq!(
        r.focus(r.focus_ticket(h, true).unwrap(), None),
        Ok(applied(2))
    );
    let stale = r.prepare(&[], &[], &BTreeSet::new()).unwrap();
    r.declare(0, Kind::Element, None).unwrap();
    assert_eq!(r.commit(stale), Err(Error::StaleCandidate));
}

#[test]
fn retained_nodes_survive_reorder_but_replaced_or_remounted_nodes_reject_old_focus() {
    let mut r = Registry::new(7);
    let first = r.declare(0, Kind::Focusable, Some(0)).unwrap();
    let second = r.declare(0, Kind::Focusable, Some(0)).unwrap();
    let a = attached(first, 10);
    let b = attached(second, 20);
    commit(&mut r, &[a.clone(), b.clone()], &[]);
    let ticket = r.focus_ticket(first, true).unwrap();
    commit(&mut r, &[b.clone(), a.clone()], &[]);
    assert_eq!(r.focus(ticket, None), Ok(applied(10)));
    commit(&mut r, &[b.clone(), attached(first, 11)], &[]);
    assert_eq!(r.focus(ticket, None), Ok(FocusDecision::NotMounted));
    let replacement = r.focus_ticket(first, true).unwrap();
    commit(&mut r, std::slice::from_ref(&b), &[]);
    commit(&mut r, &[b, attached(first, 11)], &[]);
    assert_eq!(
        r.focus(replacement, None),
        Ok(FocusDecision::NotMounted),
        "even a reused node ID cannot undo an observed detach"
    );
}

#[test]
fn unattached_tickets_never_retarget_but_post_commit_requests_can_focus() {
    let mut r = Registry::new(1);
    let h = r.declare(0, Kind::Focusable, None).unwrap();
    let missing = r.focus_ticket(h, true).unwrap();
    commit(&mut r, &[attached(h, 1)], &[]);
    assert_eq!(r.focus(missing, None), Ok(FocusDecision::NotMounted));
    assert_eq!(
        r.focus(r.focus_ticket(h, true).unwrap(), None),
        Ok(applied(1))
    );
}

#[test]
fn focus_checks_current_visibility_enabled_state_and_innermost_modal() {
    let mut r = Registry::new(1);
    let h = r.declare(0, Kind::Focusable, None).unwrap();
    let mut a = attached(h, 1);
    a.modal = Some(NodeId(20));
    commit(&mut r, &[a.clone()], &[]);
    let ticket = r.focus_ticket(h, true).unwrap();
    assert_eq!(
        r.focus(ticket, Some(NodeId(10))),
        Ok(FocusDecision::BlockedByModal)
    );
    assert_eq!(r.focus(ticket, Some(NodeId(20))), Ok(applied(1)));
    for (visible, enabled) in [(false, true), (true, false), (false, false)] {
        a.visible = visible;
        a.enabled = enabled;
        commit(&mut r, &[a.clone()], &[]);
        assert_eq!(
            r.focus(ticket, Some(NodeId(20))),
            Ok(FocusDecision::NotFocusable)
        );
    }
}

#[test]
fn aliases_preserve_kind_and_source_generation_without_transferring_ownership() {
    let mut r = Registry::new(1);
    let caller = r.declare(1, Kind::Focusable, None).unwrap();
    let middle = r.declare(2, Kind::Focusable, None).unwrap();
    let child = r.declare(3, Kind::TextInput, None).unwrap();
    let aliases = [
        Alias {
            consumer: caller,
            exported: middle,
        },
        Alias {
            consumer: middle,
            exported: child,
        },
    ];
    commit(&mut r, &[attached(child, 4)], &aliases);
    let ticket = r.focus_ticket(caller, true).unwrap();
    assert_eq!(r.focus(ticket, None), Ok(applied(4)));
    commit(&mut r, &[attached(child, 4)], &aliases);
    assert_eq!(
        r.focus(ticket, None),
        Ok(applied(4)),
        "unchanged aliases retain pending focus"
    );
    r.retire_scope(2).unwrap();
    assert_eq!(
        r.focus(ticket, None),
        Ok(FocusDecision::NotMounted),
        "retiring an intermediate export must break aliases through it"
    );
    assert_eq!(
        r.focus(r.focus_ticket(child, true).unwrap(), None),
        Ok(applied(4))
    );
    assert_eq!(
        r.focus_ticket(middle, true).unwrap_err(),
        Error::RetiredReference
    );
    let replacement = r.declare(2, Kind::Focusable, None).unwrap();
    assert_ne!(replacement, middle);
    commit(
        &mut r,
        &[attached(child, 4)],
        &[
            Alias {
                consumer: caller,
                exported: replacement,
            },
            Alias {
                consumer: replacement,
                exported: child,
            },
        ],
    );
    assert_eq!(
        r.focus(r.focus_ticket(caller, true).unwrap(), None),
        Ok(applied(4))
    );
    assert_eq!(
        r.focus(ticket, None),
        Ok(FocusDecision::NotMounted),
        "remapping through a new intermediate instance cannot resurrect an old request"
    );
    r.retire_scope(3).unwrap();
    assert_eq!(
        r.focus(r.focus_ticket(caller, true).unwrap(), None),
        Ok(FocusDecision::NotMounted)
    );
}

#[test]
fn alias_graph_rejects_cycles_duplicates_incompatible_views_and_direct_attachment() {
    let mut r = Registry::new(1);
    let a = r.declare(0, Kind::Focusable, None).unwrap();
    let b = r.declare(1, Kind::Focusable, None).unwrap();
    let edge = Alias {
        consumer: a,
        exported: b,
    };
    assert_eq!(
        r.prepare(
            &[],
            &[
                edge,
                Alias {
                    consumer: b,
                    exported: a
                }
            ],
            &BTreeSet::new()
        )
        .unwrap_err(),
        Error::AliasCycle
    );
    assert_eq!(
        r.prepare(&[], &[edge, edge], &BTreeSet::new()).unwrap_err(),
        Error::DuplicateAlias
    );
    assert_eq!(
        r.prepare(&[attached(a, 1)], &[edge], &BTreeSet::new())
            .unwrap_err(),
        Error::DuplicateAttachment
    );
    assert_eq!(
        r.prepare(
            &[],
            &[Alias {
                consumer: a,
                exported: b.weaken(Kind::Element).unwrap()
            }],
            &BTreeSet::new()
        )
        .unwrap_err(),
        Error::Kind
    );
    assert_eq!(
        r.prepare(&[attached(a, 1), attached(b, 1)], &[], &BTreeSet::new())
            .unwrap_err(),
        Error::DuplicateAttachment
    );
}

#[test]
fn relationships_use_complete_candidate_and_ordinal_ids_with_collision_rejection() {
    let mut r = Registry::new(42);
    let input = r.declare(0, Kind::TextInput, None).unwrap();
    let missing = r.declare(0, Kind::Element, None).unwrap();
    let candidate = r
        .prepare(&[attached(input, 1)], &[], &BTreeSet::new())
        .unwrap();
    let label = r
        .relationship(&candidate, NodeId(9), RelationshipKind::LabelFor, &[input])
        .unwrap();
    assert_eq!(label.ids, ["uix-ref-42-1"]);
    let description = r
        .relationship(
            &candidate,
            NodeId(9),
            RelationshipKind::DescribedBy,
            &[missing, input, input],
        )
        .unwrap();
    assert_eq!(description.ids, label.ids);
    let collision = BTreeSet::from([label.ids[0].clone()]);
    assert_eq!(
        r.prepare(&[attached(input, 1)], &[], &collision)
            .unwrap_err(),
        Error::IdCollision
    );
    assert_eq!(
        r.relationship(
            &candidate,
            NodeId(9),
            RelationshipKind::LabelFor,
            &[missing]
        )
        .unwrap_err(),
        Error::Kind
    );
    assert_eq!(
        r.relationship(
            &candidate,
            NodeId(9),
            RelationshipKind::Controls,
            &[input; 33]
        )
        .unwrap()
        .ids,
        label.ids
    );
    assert_eq!(
        r.relationship(
            &candidate,
            NodeId(9),
            RelationshipKind::Controls,
            &[input; 1001]
        )
        .unwrap_err(),
        Error::Limit
    );
    assert_eq!(
        r.relationship(
            &candidate,
            NodeId(9),
            RelationshipKind::LabelFor,
            &[input; 2]
        )
        .unwrap_err(),
        Error::Limit
    );
}

#[test]
fn active_descendants_require_visible_attached_members_of_the_controlled_composite() {
    let mut r = Registry::new(1);
    let option = r.declare(0, Kind::Option, None).unwrap();
    let mut a = attached(option, 10);
    a.composite = Some(NodeId(5));
    for (visible, source, accepted) in [(true, 5, true), (false, 5, false), (true, 6, false)] {
        a.visible = visible;
        let candidate = r.prepare(&[a.clone()], &[], &BTreeSet::new()).unwrap();
        let result = r
            .relationship(
                &candidate,
                NodeId(source),
                RelationshipKind::ActiveDescendant,
                &[option],
            )
            .unwrap();
        assert_eq!(!result.ids.is_empty(), accepted);
        assert_eq!(result.invalid_active_descendant, !accepted);
        assert!(
            !r.relationship(
                &candidate,
                NodeId(source),
                RelationshipKind::Controls,
                &[option]
            )
            .unwrap()
            .ids
            .is_empty(),
            "controls may target hidden mounted content"
        );
    }
    let pending = r.prepare(&[], &[], &BTreeSet::new()).unwrap();
    assert!(
        r.relationship(
            &pending,
            NodeId(5),
            RelationshipKind::ActiveDescendant,
            &[option]
        )
        .unwrap()
        .ids
        .is_empty()
    );
    assert!(
        r.relationship(
            &pending,
            NodeId(5),
            RelationshipKind::ActiveDescendant,
            &[option]
        )
        .unwrap()
        .invalid_active_descendant
    );
}

#[test]
fn relationship_limit_counts_distinct_slots_including_unattached_ones() {
    let mut r = Registry::new(1);
    let references: Vec<_> = (0..33)
        .map(|_| r.declare(0, Kind::Element, None).unwrap())
        .collect();
    let candidate = r.prepare(&[], &[], &BTreeSet::new()).unwrap();
    assert!(
        r.relationship(
            &candidate,
            NodeId(1),
            RelationshipKind::Controls,
            &references[..32]
        )
        .is_ok()
    );
    assert_eq!(
        r.relationship(
            &candidate,
            NodeId(1),
            RelationshipKind::Controls,
            &references
        )
        .unwrap_err(),
        Error::Limit
    );
}

#[test]
fn references_and_prepared_candidates_cannot_cross_actor_boundaries_or_survive_retirement() {
    let mut a = Registry::new(1);
    let mut b = Registry::new(2);
    let h = a.declare(0, Kind::Focusable, None).unwrap();
    let local = b.declare(0, Kind::Focusable, None).unwrap();
    assert_eq!(
        b.prepare(&[attached(h, 1)], &[], &BTreeSet::new())
            .unwrap_err(),
        Error::ForeignOwner
    );
    assert_eq!(
        b.prepare(
            &[],
            &[Alias {
                consumer: local,
                exported: h
            }],
            &BTreeSet::new()
        )
        .unwrap_err(),
        Error::ForeignOwner
    );
    let candidate = a.prepare(&[], &[], &BTreeSet::new()).unwrap();
    assert_eq!(
        b.relationship(&candidate, NodeId(1), RelationshipKind::Controls, &[local])
            .unwrap_err(),
        Error::ForeignOwner
    );
    assert_eq!(b.commit(candidate), Err(Error::ForeignOwner));
    commit(&mut a, &[attached(h, 1)], &[]);
    let ticket = a.focus_ticket(h, true).unwrap();
    assert_eq!(b.focus(ticket, None), Err(Error::ForeignOwner));
    let pending = a.prepare(&[], &[], &BTreeSet::new()).unwrap();
    a.retire();
    assert_eq!(a.commit(pending), Err(Error::RetiredOwner));
    assert_eq!(a.focus(ticket, None), Err(Error::RetiredOwner));
    assert_eq!(a.declare(0, Kind::Element, None), Err(Error::RetiredOwner));
}

#[test]
fn keyed_registry_limits_count_live_aliases_and_are_scoped_per_instance() {
    let mut r = Registry::new(1);
    let exported = r.declare(0, Kind::TextInput, None).unwrap();
    let mut aliases = Vec::new();
    for _ in 0..1001 {
        let consumer = r.declare(1, Kind::Focusable, Some(0)).unwrap();
        aliases.push(Alias { consumer, exported });
    }
    let node = attached(exported, 1);
    assert!(
        r.prepare(
            std::slice::from_ref(&node),
            &aliases[..1000],
            &BTreeSet::new()
        )
        .is_ok()
    );
    assert_eq!(
        r.prepare(std::slice::from_ref(&node), &aliases, &BTreeSet::new())
            .unwrap_err(),
        Error::Limit
    );
    aliases.pop();
    let other_instance = r.declare(2, Kind::Focusable, Some(0)).unwrap();
    aliases.push(Alias {
        consumer: other_instance,
        exported,
    });
    assert!(r.prepare(&[node], &aliases, &BTreeSet::new()).is_ok());
    assert_eq!(r.declare(1, Kind::Element, Some(0)), Err(Error::Kind));
    let mut direct = Registry::new(2);
    let nodes: Vec<_> = (0..1001)
        .map(|i| attached(direct.declare(0, Kind::Element, Some(0)).unwrap(), i))
        .collect();
    assert_eq!(
        direct.prepare(&nodes, &[], &BTreeSet::new()).unwrap_err(),
        Error::Limit
    );
}

#[test]
fn long_alias_chains_are_memoized_and_retirement_releases_slot_capacity() {
    let mut r = Registry::new(1);
    let handles: Vec<_> = (0..50_000)
        .map(|_| r.declare(0, Kind::Focusable, None).unwrap())
        .collect();
    assert_eq!(r.declare(0, Kind::Focusable, None), Err(Error::Limit));
    let aliases: Vec<_> = handles
        .windows(2)
        .map(|h| Alias {
            consumer: h[0],
            exported: h[1],
        })
        .collect();
    commit(&mut r, &[attached(*handles.last().unwrap(), 1)], &aliases);
    assert_eq!(
        r.focus(r.focus_ticket(handles[0], true).unwrap(), None),
        Ok(applied(1))
    );
    r.retire_scope(0).unwrap();
    let replacement = r.declare(0, Kind::Focusable, None).unwrap();
    assert_ne!(replacement, handles[0]);
    assert_eq!(
        r.focus_ticket(handles[0], true).unwrap_err(),
        Error::RetiredReference
    );
}
