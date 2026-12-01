//! Deterministic reference attachment state. No DOM, source lookup, or browser effects.
//!
//! The host supplies opaque actor/scope/node identities; source keys never become IDs.
//! Handles and prepared candidates deliberately have no serialization implementation.
//! This model is infrastructure for UIX-02; it does not admit reference source syntax.
pub use crate::values::references::Kind;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_SLOTS: usize = crate::limits::DEFAULT.reference_slots;
pub const MAX_COLLECTION: usize = crate::limits::DEFAULT.reference_collection;
pub const MAX_RELATIONSHIP: usize = crate::limits::DEFAULT.reference_relationships;
pub const MAX_ID_BYTES: usize = crate::limits::DEFAULT.reference_id_bytes;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Handle {
    owner: u64,
    slot: u64,
    kind: Kind,
}
impl Handle {
    pub fn kind(self) -> Kind {
        self.kind
    }
    pub fn weaken(self, expected: Kind) -> Result<Self, Error> {
        if !self.kind.admits(expected) {
            return Err(Error::Kind);
        }
        Ok(Self {
            kind: expected,
            ..self
        })
    }
}

/// IDs are host-issued incarnations, never author values or hashes of private keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NodeId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    ForeignOwner,
    RetiredOwner,
    RetiredReference,
    Kind,
    DuplicateAttachment,
    DuplicateAlias,
    AliasCycle,
    IdCollision,
    Limit,
    StaleCandidate,
}

#[derive(Clone, Debug)]
struct Declaration {
    scope: u64,
    kind: Kind,
    collection: Option<u64>,
}

/// Facts established by checked native/host admission and candidate tree analysis.
/// The browser adapter must refresh visibility, enabled state and modal ownership
/// before executing an effect. None of these facts come from authored JS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub reference: Handle,
    pub node: NodeId,
    pub kinds: BTreeSet<Kind>,
    pub visible: bool,
    pub enabled: bool,
    pub composite: Option<NodeId>,
    pub modal: Option<NodeId>,
}

#[derive(Clone, Copy, Debug)]
pub struct Alias {
    /// The caller's otherwise unattached slot.
    pub consumer: Handle,
    /// The component's exported slot; ownership stays with this slot.
    pub exported: Handle,
}

#[derive(Clone, Debug)]
struct Mounted {
    facts: Attachment,
    generation: u64,
    id: String,
}

#[derive(Clone, Debug)]
struct AliasGeneration {
    next: u64,
    next_generation: u64,
    generation: u64,
}

/// A complete validated snapshot. Preparation never changes the live registry.
#[derive(Debug)]
pub struct Prepared {
    owner: u64,
    revision: u64,
    next_generation: u64,
    mounted: BTreeMap<u64, Mounted>,
    aliases: BTreeMap<u64, u64>,
    edges: BTreeMap<u64, u64>,
    alias_generations: BTreeMap<u64, AliasGeneration>,
}

pub struct Registry {
    owner: u64,
    live: bool,
    revision: u64,
    next_slot: u64,
    next_generation: u64,
    declarations: BTreeMap<u64, Declaration>,
    mounted: BTreeMap<u64, Mounted>,
    aliases: BTreeMap<u64, u64>,
    edges: BTreeMap<u64, u64>,
    alias_generations: BTreeMap<u64, AliasGeneration>,
    collections: BTreeMap<(u64, u64), Kind>,
}

#[derive(Clone, Copy, Debug)]
pub struct FocusTicket {
    requested: Handle,
    target: Option<(u64, NodeId, u64)>,
    prevent_scroll: bool,
    alias_generation: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusDecision {
    Apply { node: NodeId, prevent_scroll: bool },
    NotMounted,
    NotFocusable,
    BlockedByModal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipKind {
    LabelFor,
    Controls,
    LabelledBy,
    DescribedBy,
    ActiveDescendant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relationship {
    /// Empty means omit the attribute. No dangling ID is emitted.
    pub ids: Vec<String>,
    pub invalid_active_descendant: bool,
}

impl Registry {
    /// `owner` must be a fresh host-issued actor incarnation, unique in the document.
    pub fn new(owner: u64) -> Self {
        Self {
            owner,
            live: true,
            revision: 0,
            next_slot: 0,
            next_generation: 0,
            declarations: BTreeMap::new(),
            mounted: BTreeMap::new(),
            aliases: BTreeMap::new(),
            edges: BTreeMap::new(),
            alias_generations: BTreeMap::new(),
            collections: BTreeMap::new(),
        }
    }

    fn live(&self) -> Result<(), Error> {
        if self.live {
            Ok(())
        } else {
            Err(Error::RetiredOwner)
        }
    }

    fn declaration(&self, handle: Handle) -> Result<&Declaration, Error> {
        self.live()?;
        if handle.owner != self.owner {
            return Err(Error::ForeignOwner);
        }
        let declaration = self
            .declarations
            .get(&handle.slot)
            .ok_or(Error::RetiredReference)?;
        if !declaration.kind.admits(handle.kind) {
            return Err(Error::Kind);
        }
        Ok(declaration)
    }

    /// The compiler/host keeps declaration lookup and the existing keyed identity
    /// codec outside this model. `collection` is scoped by its owning instance.
    pub fn declare(
        &mut self,
        scope: u64,
        kind: Kind,
        collection: Option<u64>,
    ) -> Result<Handle, Error> {
        self.live()?;
        if self.declarations.len() >= crate::limits::reference_slots() {
            return Err(Error::Limit);
        }
        if let Some(collection) = collection
            && self
                .collections
                .get(&(scope, collection))
                .is_some_and(|k| *k != kind)
        {
            return Err(Error::Kind);
        }
        let slot = self.next_slot.checked_add(1).ok_or(Error::Limit)?;
        let revision = self.revision.checked_add(1).ok_or(Error::Limit)?;
        self.declarations.insert(
            slot,
            Declaration {
                scope,
                kind,
                collection,
            },
        );
        if let Some(collection) = collection {
            self.collections.insert((scope, collection), kind);
        }
        self.next_slot = slot;
        self.revision = revision;
        Ok(Handle {
            owner: self.owner,
            slot,
            kind,
        })
    }

    pub fn prepare(
        &self,
        attachments: &[Attachment],
        aliases: &[Alias],
        legacy_ids: &BTreeSet<String>,
    ) -> Result<Prepared, Error> {
        self.live()?;
        if attachments.len() > crate::limits::reference_slots()
            || aliases.len() > crate::limits::reference_slots()
            || legacy_ids.len() > crate::limits::reference_slots()
        {
            return Err(Error::Limit);
        }
        let mut bytes = 0usize;
        for id in legacy_ids {
            bytes = bytes.checked_add(id.len()).ok_or(Error::Limit)?;
            if bytes > crate::limits::reference_id_bytes() {
                return Err(Error::Limit);
            }
        }
        let mut mounted = BTreeMap::new();
        let mut nodes = BTreeSet::new();
        let mut counts = BTreeMap::new();
        let mut next_generation = self.next_generation;
        for facts in attachments {
            let d = self.declaration(facts.reference)?;
            if !facts.kinds.iter().any(|k| k.admits(d.kind)) {
                return Err(Error::Kind);
            }
            if mounted.contains_key(&facts.reference.slot) || !nodes.insert(facts.node) {
                return Err(Error::DuplicateAttachment);
            }
            if let Some(collection) = d.collection {
                let count = counts.entry((d.scope, collection)).or_insert(0);
                *count += 1;
                if *count > crate::limits::reference_collection() {
                    return Err(Error::Limit);
                }
            }
            let generation = match self.mounted.get(&facts.reference.slot) {
                Some(old) if old.facts.node == facts.node => old.generation,
                _ => {
                    next_generation = next_generation.checked_add(1).ok_or(Error::Limit)?;
                    next_generation
                }
            };
            let id = format!("uix-ref-{}-{}", self.owner, facts.reference.slot);
            if legacy_ids.contains(&id) {
                return Err(Error::IdCollision);
            }
            mounted.insert(
                facts.reference.slot,
                Mounted {
                    facts: facts.clone(),
                    generation,
                    id,
                },
            );
        }
        let mut edges = BTreeMap::new();
        for alias in aliases {
            let consumer = self.declaration(alias.consumer)?;
            self.declaration(alias.exported)?;
            if !alias.exported.kind.admits(consumer.kind) {
                return Err(Error::Kind);
            }
            if mounted.contains_key(&alias.consumer.slot) {
                return Err(Error::DuplicateAttachment);
            }
            if edges
                .insert(alias.consumer.slot, alias.exported.slot)
                .is_some()
            {
                return Err(Error::DuplicateAlias);
            }
        }
        let (resolved, order) = resolve_aliases(&edges)?;
        for (slot, target) in &resolved {
            if mounted.contains_key(target) {
                let d = &self.declarations[slot];
                if let Some(collection) = d.collection {
                    let count = counts.entry((d.scope, collection)).or_insert(0);
                    *count += 1;
                    if *count > crate::limits::reference_collection() {
                        return Err(Error::Limit);
                    }
                }
            }
        }
        let mut alias_generations: BTreeMap<u64, AliasGeneration> = BTreeMap::new();
        for slot in order {
            let next = edges[&slot];
            let target_generation = alias_generations
                .get(&next)
                .map(|a| a.generation)
                .or_else(|| mounted.get(&next).map(|m| m.generation))
                .unwrap_or(0);
            let generation = match self.alias_generations.get(&slot) {
                Some(old) if old.next == next && old.next_generation == target_generation => {
                    old.generation
                }
                _ => {
                    next_generation = next_generation.checked_add(1).ok_or(Error::Limit)?;
                    next_generation
                }
            };
            alias_generations.insert(
                slot,
                AliasGeneration {
                    next,
                    next_generation: target_generation,
                    generation,
                },
            );
        }
        Ok(Prepared {
            owner: self.owner,
            revision: self.revision,
            next_generation,
            mounted,
            aliases: resolved,
            edges,
            alias_generations,
        })
    }

    pub fn commit(&mut self, candidate: Prepared) -> Result<(), Error> {
        self.live()?;
        if candidate.owner != self.owner {
            return Err(Error::ForeignOwner);
        }
        if candidate.revision != self.revision {
            return Err(Error::StaleCandidate);
        }
        let revision = self.revision.checked_add(1).ok_or(Error::Limit)?;
        self.mounted = candidate.mounted;
        self.aliases = candidate.aliases;
        self.edges = candidate.edges;
        self.alias_generations = candidate.alias_generations;
        self.next_generation = candidate.next_generation;
        self.revision = revision;
        Ok(())
    }

    /// Removes values owned by a component incarnation, without retaining tombstones.
    /// Slot/generation counters never rewind, so a remount cannot resurrect tickets.
    pub fn retire_scope(&mut self, scope: u64) -> Result<(), Error> {
        self.live()?;
        let attachments: Vec<_> = self
            .mounted
            .iter()
            .filter(|(slot, _)| self.declarations[slot].scope != scope)
            .map(|(_, m)| m.facts.clone())
            .collect();
        let aliases: Vec<_> = self
            .edges
            .iter()
            .filter(|(slot, target)| {
                self.declarations[slot].scope != scope && self.declarations[target].scope != scope
            })
            .map(|(slot, target)| Alias {
                consumer: Handle {
                    owner: self.owner,
                    slot: *slot,
                    kind: self.declarations[slot].kind,
                },
                exported: Handle {
                    owner: self.owner,
                    slot: *target,
                    kind: self.declarations[target].kind,
                },
            })
            .collect();
        // Prepare first: even counter exhaustion cannot partially retire a scope.
        let candidate = self.prepare(&attachments, &aliases, &BTreeSet::new())?;
        self.commit(candidate)?;
        self.declarations.retain(|_, d| d.scope != scope);
        self.collections.retain(|(owner, _), _| *owner != scope);
        Ok(())
    }

    pub fn retire(&mut self) {
        self.live = false;
        self.declarations.clear();
        self.mounted.clear();
        self.aliases.clear();
        self.edges.clear();
        self.alias_generations.clear();
        self.collections.clear();
    }

    pub fn focus_ticket(
        &self,
        reference: Handle,
        prevent_scroll: bool,
    ) -> Result<FocusTicket, Error> {
        self.declaration(reference)?;
        if !reference.kind.admits(Kind::Focusable) {
            return Err(Error::Kind);
        }
        let target = *self.aliases.get(&reference.slot).unwrap_or(&reference.slot);
        Ok(FocusTicket {
            requested: reference,
            target: self
                .mounted
                .get(&target)
                .map(|m| (target, m.facts.node, m.generation)),
            prevent_scroll,
            alias_generation: self
                .alias_generations
                .get(&reference.slot)
                .map(|a| a.generation),
        })
    }

    /// Returns a command, never performs focus. Missing/stale tickets cannot retarget.
    pub fn focus(
        &self,
        ticket: FocusTicket,
        active_modal: Option<NodeId>,
    ) -> Result<FocusDecision, Error> {
        self.declaration(ticket.requested)?;
        if self
            .alias_generations
            .get(&ticket.requested.slot)
            .map(|a| a.generation)
            != ticket.alias_generation
        {
            return Ok(FocusDecision::NotMounted);
        }
        let Some((slot, node, generation)) = ticket.target else {
            return Ok(FocusDecision::NotMounted);
        };
        if *self
            .aliases
            .get(&ticket.requested.slot)
            .unwrap_or(&ticket.requested.slot)
            != slot
        {
            return Ok(FocusDecision::NotMounted);
        }
        let Some(m) = self.mounted.get(&slot) else {
            return Ok(FocusDecision::NotMounted);
        };
        if m.facts.node != node || m.generation != generation {
            return Ok(FocusDecision::NotMounted);
        }
        if !m.facts.visible
            || !m.facts.enabled
            || !m.facts.kinds.iter().any(|k| k.admits(Kind::Focusable))
        {
            return Ok(FocusDecision::NotFocusable);
        }
        if active_modal.is_some() && m.facts.modal != active_modal {
            return Ok(FocusDecision::BlockedByModal);
        }
        Ok(FocusDecision::Apply {
            node,
            prevent_scroll: ticket.prevent_scroll,
        })
    }

    /// Resolve against the whole prepared tree, before browser mutation. Unattached
    /// relationships are omitted; invalid active descendants also return a diagnostic.
    pub fn relationship(
        &self,
        candidate: &Prepared,
        source: NodeId,
        kind: RelationshipKind,
        references: &[Handle],
    ) -> Result<Relationship, Error> {
        self.live()?;
        if candidate.owner != self.owner {
            return Err(Error::ForeignOwner);
        }
        if candidate.revision != self.revision {
            return Err(Error::StaleCandidate);
        }
        if references.len() > crate::limits::reference_collection()
            || matches!(
                kind,
                RelationshipKind::LabelFor | RelationshipKind::ActiveDescendant
            ) && references.len() > 1
        {
            return Err(Error::Limit);
        }
        let mut result = Relationship {
            ids: Vec::new(),
            invalid_active_descendant: false,
        };
        let mut distinct = BTreeSet::new();
        for reference in references {
            self.declaration(*reference)?;
            distinct.insert(reference.slot);
            if distinct.len() > crate::limits::reference_relationships() {
                return Err(Error::Limit);
            }
            let valid_kind = match kind {
                RelationshipKind::LabelFor => reference.kind.admits(Kind::Labelable),
                RelationshipKind::ActiveDescendant => {
                    matches!(reference.kind, Kind::Option | Kind::GridCell)
                }
                _ => reference.kind.admits(Kind::Element),
            };
            if !valid_kind {
                return Err(Error::Kind);
            }
            let slot = candidate
                .aliases
                .get(&reference.slot)
                .unwrap_or(&reference.slot);
            let Some(m) = candidate.mounted.get(slot) else {
                if kind == RelationshipKind::ActiveDescendant {
                    result.invalid_active_descendant = true;
                }
                continue;
            };
            if kind == RelationshipKind::ActiveDescendant
                && (!m.facts.visible || m.facts.composite != Some(source))
            {
                result.invalid_active_descendant = true;
                continue;
            }
            if !result.ids.contains(&m.id) {
                result.ids.push(m.id.clone());
            }
        }
        Ok(result)
    }
}

// Resolve every edge once; memoization avoids quadratic alias-chain walks.
fn resolve_aliases(edges: &BTreeMap<u64, u64>) -> Result<(BTreeMap<u64, u64>, Vec<u64>), Error> {
    let mut resolved = BTreeMap::new();
    let mut order = Vec::new();
    for start in edges.keys() {
        let mut current = *start;
        let mut path = Vec::new();
        let mut visiting = BTreeSet::new();
        while let Some(next) = edges.get(&current) {
            if let Some(root) = resolved.get(&current) {
                current = *root;
                break;
            }
            if !visiting.insert(current) {
                return Err(Error::AliasCycle);
            }
            path.push(current);
            current = *next;
        }
        for slot in path.into_iter().rev() {
            resolved.insert(slot, current);
            order.push(slot);
        }
    }
    Ok((resolved, order))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attachment(reference: Handle) -> Attachment {
        Attachment {
            reference,
            node: NodeId(1),
            kinds: BTreeSet::from([Kind::Focusable]),
            visible: true,
            enabled: true,
            composite: None,
            modal: None,
        }
    }

    #[test]
    fn exhausted_counters_do_not_publish_partial_state() {
        let mut registry = Registry::new(1);
        registry.next_slot = u64::MAX;
        assert_eq!(registry.declare(0, Kind::Element, None), Err(Error::Limit));
        assert!(registry.declarations.is_empty());
        assert_eq!(registry.revision, 0);
        registry.next_slot = 0;
        let h = registry.declare(0, Kind::Focusable, None).unwrap();
        let facts = attachment(h);
        let candidate = registry
            .prepare(std::slice::from_ref(&facts), &[], &BTreeSet::new())
            .unwrap();
        registry.commit(candidate).unwrap();
        let ticket = registry.focus_ticket(h, true).unwrap();
        registry.next_generation = u64::MAX;
        let mut replacement = facts;
        replacement.node = NodeId(2);
        assert_eq!(
            registry
                .prepare(&[replacement], &[], &BTreeSet::new())
                .unwrap_err(),
            Error::Limit
        );
        registry.revision = u64::MAX;
        assert_eq!(registry.declare(0, Kind::Element, None), Err(Error::Limit));
        let candidate = registry.prepare(&[], &[], &BTreeSet::new()).unwrap();
        assert_eq!(registry.commit(candidate), Err(Error::Limit));
        assert_eq!(registry.retire_scope(0), Err(Error::Limit));
        assert_eq!(registry.declarations.len(), 1);
        assert_eq!(
            registry.focus(ticket, None),
            Ok(FocusDecision::Apply {
                node: NodeId(1),
                prevent_scroll: true
            })
        );
    }

    #[test]
    fn alias_generation_exhaustion_cannot_partially_retire_a_scope() {
        let mut registry = Registry::new(1);
        let handles: Vec<_> = (0..4)
            .map(|scope| registry.declare(scope, Kind::Focusable, None).unwrap())
            .collect();
        let aliases: Vec<_> = handles
            .windows(2)
            .map(|h| Alias {
                consumer: h[1],
                exported: h[0],
            })
            .collect();
        let candidate = registry
            .prepare(&[attachment(handles[0])], &aliases, &BTreeSet::new())
            .unwrap();
        registry.commit(candidate).unwrap();
        let ticket = registry.focus_ticket(handles[3], true).unwrap();
        registry.next_generation = u64::MAX;
        assert_eq!(registry.retire_scope(1), Err(Error::Limit));
        assert_eq!(registry.declarations.len(), 4);
        assert_eq!(
            registry.focus(ticket, None),
            Ok(FocusDecision::Apply {
                node: NodeId(1),
                prevent_scroll: true
            })
        );
    }
}
