//! Pure actor/session accounting kernel for document and doc_text storage.
//! Host integration owns payloads and must reserve before constructing them.
//! Handles contain no payload or authority to read another actor's storage.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

pub const ACTOR_BYTES: usize = crate::limits::DEFAULT.document_actor_bytes;
pub const SESSION_BYTES: usize = crate::limits::DEFAULT.document_session_bytes;
pub const ACTOR_DOCUMENTS: usize = crate::limits::DEFAULT.document_actor_documents;
// Roots represent state, props, queued actions/events, views, and temporaries.
// This defensive metadata bound exceeds the ordinary per-value node ceiling.
pub const ACTOR_ROOTS: usize = crate::limits::DEFAULT.document_actor_roots;
pub const ROOT_ALIASES: usize = crate::limits::DEFAULT.document_root_aliases;

/// Pure target kernel; the host supplies payload storage and lifecycle roots.
pub fn javascript() -> String {
    super::retention_javascript::SOURCE
        .replace(
            "@ACTOR_BYTES@",
            &crate::limits::document_actor_bytes().to_string(),
        )
        .replace(
            "@SESSION_BYTES@",
            &crate::limits::document_session_bytes().to_string(),
        )
        .replace(
            "@ACTOR_DOCUMENTS@",
            &crate::limits::document_actor_documents().to_string(),
        )
        .replace(
            "@ACTOR_ROOTS@",
            &crate::limits::document_actor_roots().to_string(),
        )
        .replace(
            "@ROOT_ALIASES@",
            &crate::limits::document_root_aliases().to_string(),
        )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Actor(u64, u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Root(u64, u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Backing(u64, u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Document,
    Text,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Owner,
    Retired,
    Limit,
    InvalidReservation,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub bytes: usize,
    pub documents: usize,
    pub roots: usize,
}
#[derive(Clone, Debug)]
struct Entry {
    actor: Actor,
    kind: Kind,
    bytes: usize,
    roots: usize,
}
#[derive(Clone, Debug)]
enum Retained {
    Values(BTreeSet<Backing>),
    Reservation { bytes: usize, document: bool },
}
#[derive(Clone, Debug)]
struct RootEntry {
    actor: Actor,
    retained: Retained,
}

/// One ledger per host session. All identities are monotonic and never reused.
/// Mutations reject atomically. Payload storage must be released for backings
/// returned by replace/release/retire; the ledger itself retains no content.
#[derive(Debug)]
pub struct Ledger {
    session: u64,
    sequence: u64,
    actors: BTreeMap<Actor, Usage>,
    actor_roots: BTreeMap<Actor, BTreeSet<Root>>,
    roots: BTreeMap<Root, RootEntry>,
    backings: BTreeMap<Backing, Entry>,
    bytes: usize,
}
impl Ledger {
    pub fn new() -> Result<Self, Error> {
        let session = NEXT_SESSION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        Ok(Self {
            session,
            sequence: 0,
            actors: BTreeMap::new(),
            actor_roots: BTreeMap::new(),
            roots: BTreeMap::new(),
            backings: BTreeMap::new(),
            bytes: 0,
        })
    }
    fn next(&mut self) -> Result<u64, Error> {
        self.sequence = self.sequence.checked_add(1).ok_or(Error::Limit)?;
        Ok(self.sequence)
    }
    pub fn actor(&mut self) -> Result<Actor, Error> {
        let actor = Actor(self.session, self.next()?);
        self.actors.insert(actor, Usage::default());
        self.actor_roots.insert(actor, BTreeSet::new());
        Ok(actor)
    }
    pub fn usage(&self, actor: Actor) -> Result<Usage, Error> {
        self.actors.get(&actor).copied().ok_or(Error::Retired)
    }
    pub fn session_bytes(&self) -> usize {
        self.bytes
    }
    fn root(&self, actor: Actor, root: Root) -> Result<&RootEntry, Error> {
        self.usage(actor)?;
        let entry = self.roots.get(&root).ok_or(Error::Retired)?;
        if entry.actor != actor {
            return Err(Error::Owner);
        }
        Ok(entry)
    }
    fn entry(&self, actor: Actor, backing: Backing) -> Result<&Entry, Error> {
        self.usage(actor)?;
        let entry = self.backings.get(&backing).ok_or(Error::Retired)?;
        if entry.actor != actor {
            return Err(Error::Owner);
        }
        Ok(entry)
    }
    fn capacity(
        &self,
        actor: Actor,
        bytes: usize,
        documents: usize,
        roots: usize,
    ) -> Result<(), Error> {
        let old = self.usage(actor)?;
        if bytes > crate::limits::document_actor_bytes()
            || documents > crate::limits::document_actor_documents()
            || roots > crate::limits::document_actor_roots()
            || self.bytes - old.bytes + bytes > crate::limits::document_session_bytes()
        {
            return Err(Error::Limit);
        }
        Ok(())
    }
    /// Reserve a bounded temporary result before allocation/normalization.
    /// Document reservations consume a distinct-backing slot immediately.
    /// Cancel by releasing the root; admission replaces it with its actual charge.
    pub fn reserve(&mut self, actor: Actor, bytes: usize, kind: Kind) -> Result<Root, Error> {
        let old = self.usage(actor)?;
        let document = kind == Kind::Document;
        let total = old.bytes.checked_add(bytes).ok_or(Error::Limit)?;
        self.capacity(
            actor,
            total,
            old.documents + usize::from(document),
            old.roots + 1,
        )?;
        let root = Root(self.session, self.next()?);
        self.roots.insert(
            root,
            RootEntry {
                actor,
                retained: Retained::Reservation { bytes, document },
            },
        );
        self.actors.insert(
            actor,
            Usage {
                bytes: total,
                documents: old.documents + usize::from(document),
                roots: old.roots + 1,
            },
        );
        self.bytes += bytes;
        self.actor_roots.get_mut(&actor).unwrap().insert(root);
        Ok(root)
    }
    /// Convert an existing reservation into a validated backing. Admission must
    /// not allocate beyond the reservation; an underestimate rejects unchanged.
    pub fn admit(
        &mut self,
        actor: Actor,
        root: Root,
        bytes: usize,
        kind: Kind,
    ) -> Result<Backing, Error> {
        let Retained::Reservation {
            bytes: reserved,
            document,
        } = self.root(actor, root)?.retained
        else {
            return Err(Error::InvalidReservation);
        };
        if document != (kind == Kind::Document) || bytes > reserved {
            return Err(Error::InvalidReservation);
        }
        let backing = Backing(self.session, self.next()?);
        self.backings.insert(
            backing,
            Entry {
                actor,
                kind,
                bytes,
                roots: 1,
            },
        );
        self.roots.get_mut(&root).unwrap().retained = Retained::Values(BTreeSet::from([backing]));
        self.actors.get_mut(&actor).unwrap().bytes -= reserved - bytes;
        self.bytes -= reserved - bytes;
        Ok(backing)
    }
    /// Retain aliases under a new owning root. Values must already be admitted
    /// for this actor. Repeated aliases consume traversal work, not backing bytes.
    pub fn retain(&mut self, actor: Actor, aliases: &[Backing]) -> Result<Root, Error> {
        let values = self.values(actor, aliases)?;
        let old = self.usage(actor)?;
        self.capacity(actor, old.bytes, old.documents, old.roots + 1)?;
        let root = Root(self.session, self.next()?);
        for backing in &values {
            self.backings.get_mut(backing).unwrap().roots += 1;
        }
        self.roots.insert(
            root,
            RootEntry {
                actor,
                retained: Retained::Values(values),
            },
        );
        self.actors.get_mut(&actor).unwrap().roots += 1;
        self.actor_roots.get_mut(&actor).unwrap().insert(root);
        Ok(root)
    }
    fn values(&self, actor: Actor, aliases: &[Backing]) -> Result<BTreeSet<Backing>, Error> {
        self.usage(actor)?;
        if aliases.len() > crate::limits::document_root_aliases() {
            return Err(Error::Limit);
        }
        let mut values = BTreeSet::new();
        for backing in aliases {
            self.entry(actor, *backing)?;
            values.insert(*backing);
        }
        Ok(values)
    }
    /// Replace one accepted root atomically. The caller updates its state/queue
    /// only after this succeeds. Other roots and their backings remain intact.
    pub fn replace(
        &mut self,
        actor: Actor,
        root: Root,
        aliases: &[Backing],
    ) -> Result<Vec<Backing>, Error> {
        self.root(actor, root)?;
        let values = self.values(actor, aliases)?;
        // Retain first so an identity present in old and new roots stays live.
        for backing in &values {
            self.backings.get_mut(backing).unwrap().roots += 1;
        }
        let old = std::mem::replace(
            &mut self.roots.get_mut(&root).unwrap().retained,
            Retained::Values(values),
        );
        Ok(self.drop_retained(actor, old))
    }
    fn drop_retained(&mut self, actor: Actor, retained: Retained) -> Vec<Backing> {
        let mut retired = vec![];
        let usage = self.actors.get_mut(&actor).unwrap();
        match retained {
            Retained::Reservation { bytes, document } => {
                usage.bytes -= bytes;
                usage.documents -= usize::from(document);
                self.bytes -= bytes;
            }
            Retained::Values(values) => {
                for backing in values {
                    let entry = self.backings.get_mut(&backing).unwrap();
                    entry.roots -= 1;
                    if entry.roots == 0 {
                        let entry = self.backings.remove(&backing).unwrap();
                        usage.bytes -= entry.bytes;
                        usage.documents -= usize::from(entry.kind == Kind::Document);
                        self.bytes -= entry.bytes;
                        retired.push(backing);
                    }
                }
            }
        }
        retired
    }
    pub fn release(&mut self, actor: Actor, root: Root) -> Result<Vec<Backing>, Error> {
        self.root(actor, root)?;
        let entry = self.roots.remove(&root).unwrap();
        self.actor_roots.get_mut(&actor).unwrap().remove(&root);
        self.actors.get_mut(&actor).unwrap().roots -= 1;
        Ok(self.drop_retained(actor, entry.retained))
    }
    /// Actor/session retirement releases all roots, including reservations and
    /// pending work. Reusing an old actor/root/backing identity cannot revive it.
    pub fn retire(&mut self, actor: Actor) -> Result<Vec<Backing>, Error> {
        self.usage(actor)?;
        let roots: Vec<_> = self.actor_roots[&actor].iter().copied().collect();
        let mut retired = vec![];
        for root in roots {
            retired.extend(self.release(actor, root)?);
        }
        self.actors.remove(&actor);
        self.actor_roots.remove(&actor);
        Ok(retired)
    }
}
