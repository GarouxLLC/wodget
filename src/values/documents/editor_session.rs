//! Deterministic editor echo/ownership protocol. No DOM, clocks or IO.
//! Full documents belong to the value store; receipts keep only their identity.
use std::collections::VecDeque;

pub const MAX_RECEIPTS: usize = crate::limits::DEFAULT.editor_receipts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    pub digest: [u8; 32],
    pub bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub session: String,
    pub revision: u64,
    pub reset_epoch: u64,
    pub acknowledgement: Option<(String, u64)>,
    pub document: Fingerprint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetReason {
    Initial,
    Explicit,
    SessionChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    Unchanged,
    Acknowledged,
    Replace,
    Reset(ResetReason),
    Conflict,
    InvalidAck,
    ExpiredAck,
    StaleOwner,
    InvalidInput,
}

#[derive(Clone, Debug)]
struct Receipt {
    sequence: u64,
    document: Fingerprint,
}

/// A mount owns this state. Incarnations are minted by the host, never by input.
#[derive(Clone, Debug)]
pub struct Session {
    session: String,
    incarnation: String,
    revision: u64,
    reset_epoch: u64,
    sequence: u64,
    acknowledged: u64,
    document: Fingerprint,
    receipts: VecDeque<Receipt>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= crate::limits::editor_id_bytes()
}

impl Session {
    pub fn new(input: &Input, incarnation: String) -> Result<Self, Update> {
        if !valid_id(&input.session)
            || !valid_id(&incarnation)
            || input.document.bytes > crate::limits::document_wire_bytes()
        {
            return Err(Update::InvalidInput);
        }
        Ok(Self {
            session: input.session.clone(),
            incarnation,
            revision: input.revision,
            reset_epoch: input.reset_epoch,
            sequence: 0,
            acknowledged: 0,
            document: input.document,
            receipts: VecDeque::new(),
        })
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn incarnation(&self) -> &str {
        &self.incarnation
    }
    pub fn dirty(&self) -> bool {
        self.sequence > self.acknowledged
    }

    /// Record only snapshots actually published to the parent. Coalesced local
    /// transactions can advance sequence separately; a gap is not an edit loss.
    pub fn edited(&mut self, document: Fingerprint) -> Result<u64, Update> {
        if document.bytes > crate::limits::document_wire_bytes() {
            return Err(Update::InvalidInput);
        }
        let next = self.sequence.checked_add(1).ok_or(Update::InvalidInput)?;
        self.sequence = next;
        self.document = document;
        Ok(next)
    }

    pub fn published(&mut self) {
        if self
            .receipts
            .back()
            .is_some_and(|r| r.sequence == self.sequence)
        {
            return;
        }
        if self.receipts.len() == crate::limits::editor_receipts() {
            self.receipts.pop_front();
        }
        self.receipts.push_back(Receipt {
            sequence: self.sequence,
            document: self.document,
        });
    }

    /// `fresh_incarnation` is used only for an explicit reset/session change.
    /// A failed update never partially advances the accepted base.
    pub fn update(&mut self, input: &Input, fresh_incarnation: &str) -> Update {
        if !valid_id(&input.session) || input.document.bytes > crate::limits::document_wire_bytes()
        {
            return Update::InvalidInput;
        }
        let new_session = input.session != self.session;
        if !new_session && input.reset_epoch < self.reset_epoch {
            return Update::InvalidInput;
        }
        if new_session || input.reset_epoch > self.reset_epoch {
            if fresh_incarnation == self.incarnation {
                return Update::InvalidInput;
            }
            return match Self::new(input, fresh_incarnation.into()) {
                Ok(next) => {
                    *self = next;
                    Update::Reset(if new_session {
                        ResetReason::SessionChanged
                    } else {
                        ResetReason::Explicit
                    })
                }
                Err(error) => error,
            };
        }
        if let Some((incarnation, sequence)) = &input.acknowledgement {
            if incarnation != &self.incarnation {
                return Update::StaleOwner;
            }
            if input.revision <= self.revision || *sequence <= self.acknowledged {
                return Update::Unchanged;
            }
            if *sequence > self.sequence {
                return Update::InvalidAck;
            }
            let Some(receipt) = self.receipts.iter().find(|r| r.sequence == *sequence) else {
                return Update::ExpiredAck;
            };
            if receipt.document != input.document {
                return Update::InvalidAck;
            }
            self.revision = input.revision;
            self.acknowledged = *sequence;
            return Update::Acknowledged;
        }
        if input.revision <= self.revision {
            return Update::Unchanged;
        }
        if input.document == self.document {
            // An external equal-content update advances the application base,
            // but is not an acknowledgement of an unpublished local sequence.
            self.revision = input.revision;
            return Update::Unchanged;
        }
        if self.dirty() {
            return Update::Conflict;
        }
        self.revision = input.revision;
        self.document = input.document;
        self.receipts.clear();
        Update::Replace
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fingerprint(n: u8) -> Fingerprint {
        Fingerprint {
            digest: [n; 32],
            bytes: 100,
        }
    }
    fn input() -> Input {
        Input {
            session: "draft".into(),
            revision: 1,
            reset_epoch: 0,
            acknowledgement: None,
            document: fingerprint(0),
        }
    }
    #[test]
    fn delayed_echo_never_replaces_newer_edits() {
        let mut incoming = input();
        let mut session = Session::new(&incoming, "mount-1".into()).unwrap();
        session.edited(fingerprint(1)).unwrap();
        session.published();
        session.edited(fingerprint(2)).unwrap();
        session.published();
        incoming.revision = 2;
        incoming.document = fingerprint(1);
        incoming.acknowledgement = Some(("mount-1".into(), 1));
        assert_eq!(session.update(&incoming, "unused"), Update::Acknowledged);
        assert_eq!(session.document, fingerprint(2));
        assert!(session.dirty());
        incoming.revision = 3;
        incoming.document = fingerprint(2);
        incoming.acknowledgement = Some(("mount-1".into(), 2));
        assert_eq!(session.update(&incoming, "unused"), Update::Acknowledged);
        assert!(!session.dirty());
    }
    #[test]
    fn reset_invalidates_receipts_and_reused_sequences() {
        let mut incoming = input();
        let mut session = Session::new(&incoming, "mount-1".into()).unwrap();
        session.edited(fingerprint(1)).unwrap();
        session.published();
        incoming.reset_epoch = 1;
        assert_eq!(
            session.update(&incoming, "mount-2"),
            Update::Reset(ResetReason::Explicit)
        );
        assert_eq!(session.sequence(), 0);
        incoming.revision = 2;
        incoming.acknowledgement = Some(("mount-1".into(), 1));
        assert_eq!(session.update(&incoming, "unused"), Update::StaleOwner);
        assert_eq!(session.revision(), 1);
        incoming.reset_epoch = 0;
        assert_eq!(session.update(&incoming, "unused"), Update::InvalidInput);
    }
    #[test]
    fn conflicting_replacements_and_invalid_echoes_are_atomic() {
        let mut incoming = input();
        let mut session = Session::new(&incoming, "mount".into()).unwrap();
        session.edited(fingerprint(1)).unwrap();
        session.published();
        incoming.revision = 2;
        incoming.document = fingerprint(2);
        assert_eq!(session.update(&incoming, "unused"), Update::Conflict);
        incoming.acknowledgement = Some(("mount".into(), 1));
        assert_eq!(session.update(&incoming, "unused"), Update::InvalidAck);
        incoming.acknowledgement = Some(("mount".into(), 2));
        assert_eq!(session.update(&incoming, "unused"), Update::InvalidAck);
        assert_eq!(session.revision(), 1);
        assert_eq!(session.document, fingerprint(1));
    }
    #[test]
    fn coalesced_and_evicted_receipts_do_not_acknowledge_other_snapshots() {
        let mut incoming = input();
        let mut session = Session::new(&incoming, "mount".into()).unwrap();
        for _ in 0..300 {
            session.edited(fingerprint(1)).unwrap();
            session.published();
        }
        assert_eq!(session.receipts.len(), crate::limits::editor_receipts());
        incoming.revision = 2;
        incoming.document = fingerprint(1);
        incoming.acknowledgement = Some(("mount".into(), 1));
        assert_eq!(session.update(&incoming, "unused"), Update::ExpiredAck);
        session.edited(fingerprint(2)).unwrap();
        session.edited(fingerprint(3)).unwrap();
        session.published();
        incoming.acknowledgement = Some(("mount".into(), 301));
        incoming.document = fingerprint(2);
        assert_eq!(session.update(&incoming, "unused"), Update::ExpiredAck);
        assert!(session.dirty());
    }
}
