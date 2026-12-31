//! Private, opt-in transfer handshake. This host API is never an actor import.
//! A portable view and opaque local roots commit under one synchronous frame.
use transfer_core::*;
#[cfg(target_arch = "wasm32")]
mod abi;
mod package;
mod view;

pub use package::*;
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Pairing,
    Closed,
    Owner,
    Stale,
    Busy,
    Render,
    Refused(Refusal),
}
pub type Result<T> = std::result::Result<T, Error>;

/// Private VM leaf. No conversion to Value, JSON, equality, HTML or an event.
#[derive(Clone, Copy)]
pub enum Local {
    File(File),
}
impl std::fmt::Debug for Local {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<local>")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Caller {
    owner: Owner,
    actor: u32,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Key {
    caller: Caller,
    serial: u64,
}
impl Key {
    pub fn serial(self) -> u64 {
        self.serial
    }
}
pub struct Batch {
    pub key: Key,
    pub bytes: Vec<u8>,
    pub count: u32,
}
enum Pending {
    Mount,
    Selection(Ticket, Vec<File>),
    Segment(Ticket),
}
pub struct Turn {
    pub delta: Delta,
    pub batch: Option<Batch>,
}
pub struct Session {
    core: Broker,
    caller: Caller,
    view: Option<view::Renderer>,
    serial: u64,
    pending: Option<(Key, u32, Pending)>,
    live: bool,
    expires: u64,
    roots: Vec<Local>,
    closed: bool,
}
impl Session {
    /// No SSR installation or replay entry point. Authentication, epoch and
    /// independent pins come from the mount host, never an actor message.
    pub fn install(pins: Pins, image: &[u8], epoch: u64, scope: Scope) -> Result<(Self, Caller)> {
        let package::Decoded {
            placement,
            binding,
            renderer,
        } = pins.decode(image)?;
        let mut core = Broker::new(epoch, binding.mount).map_err(Error::Refused)?;
        let owner = core.bind(scope, binding).map_err(Error::Refused)?;
        let caller = Caller {
            owner,
            actor: placement.actor,
        };
        let view = if pins.path.web() {
            None
        } else {
            Some(view::Renderer::load(&placement, renderer, epoch)?)
        };
        Ok((
            Self {
                core,
                caller,
                view,
                serial: 0,
                pending: None,
                live: false,
                expires: 0,
                roots: vec![],
                closed: false,
            },
            caller,
        ))
    }
    pub fn adopted(&self) -> bool {
        self.live && !self.closed
    }
    fn check(&self, c: Caller) -> Result<()> {
        if c != self.caller {
            return Err(Error::Owner);
        }
        if self.closed {
            return Err(Error::Closed);
        }
        Ok(())
    }
    pub fn mount(&mut self, c: Caller, now: Clock) -> Result<Batch> {
        self.check(c)?;
        if self.serial != 0 {
            return Err(Error::Stale);
        }
        self.prepare(Pending::Mount, None, now)
    }
    pub fn locals(&self, c: Caller) -> Result<&[Local]> {
        self.check(c)?;
        Ok(&self.roots)
    }
    pub fn resolve(&self, c: Caller, Local::File(f): Local) -> Result<File> {
        self.check(c)?;
        if !self.core.live(c.owner, f) {
            return Err(Error::Stale);
        }
        Ok(f)
    }
    fn prepare(&mut self, p: Pending, action: Option<&str>, now: Clock) -> Result<Batch> {
        let serial = self
            .serial
            .checked_add(1)
            .filter(|n| *n < (1 << 53))
            .ok_or(Error::Closed)?;
        let (bytes, count) = match &mut self.view {
            Some(v) => v.prepare(action)?,
            None => (vec![], 1), // one synchronous, journaled Web application
        };
        self.serial = serial;
        self.expires = now
            .monotonic
            .saturating_add(120)
            .min(self.core.deadline_seconds().unwrap_or(u64::MAX));
        let key = Key {
            caller: self.caller,
            serial,
        };
        self.pending = Some((key, count, p));
        Ok(Batch { key, count, bytes })
    }
    /// A host-only action selects a checked portable projection. Actor data
    /// cannot submit a DOM acknowledgement, choose a caller, or forge a leaf.
    pub fn turn(&mut self, c: Caller, now: Clock, e: Event<'_>, projection: &str) -> Result<Turn> {
        self.check(c)?;
        if !self.live || self.pending.is_some() {
            return Err(Error::Busy);
        }
        if matches!(e, Event::Commit(..) | Event::Deliver(..) | Event::Retire) {
            return Err(Error::Stale);
        }
        let delta = self.core.apply(now, c.owner, e).map_err(Error::Refused)?;
        self.observe(&delta);
        let pending = match &delta.observation {
            Some(Observation::Selection(t, Selection::Candidate(rows))) => {
                Pending::Selection(*t, rows.iter().map(|r| r.file).collect())
            }
            Some(Observation::AwaitingCommit(t) | Observation::Recovery(t, _)) => {
                Pending::Segment(*t)
            }
            _ => return Ok(Turn { delta, batch: None }),
        };
        match self.prepare(pending, Some(projection), now) {
            Ok(batch) => Ok(Turn {
                delta,
                batch: Some(batch),
            }),
            Err(Error::Closed) => {
                let delta = self.retire(now)?;
                Ok(Turn { delta, batch: None })
            }
            Err(_) => {
                let event = match delta.observation {
                    Some(Observation::Selection(t, _)) => Event::Deliver(t, Frame::Rejected, &[]),
                    Some(Observation::AwaitingCommit(t) | Observation::Recovery(t, _)) => {
                        Event::Commit(t, Frame::Rejected)
                    }
                    _ => unreachable!(),
                };
                let delta = self
                    .core
                    .apply(now, c.owner, event)
                    .map_err(Error::Refused)?;
                self.observe(&delta);
                Ok(Turn { delta, batch: None })
            }
        }
    }
    fn observe(&mut self, d: &Delta) {
        if matches!(d.command, Some(Command::Remount(_))) {
            self.close();
        }
        self.prune();
    }
    fn prune(&mut self) {
        self.roots
            .retain(|Local::File(f)| self.core.live(self.caller.owner, *f));
    }
    /// retained is a bitmask over this exact candidate batch, never old roots.
    pub fn finish(
        &mut self,
        c: Caller,
        now: Clock,
        key: Key,
        frame: Frame,
        applied: u32,
        retained: u8,
    ) -> Result<Delta> {
        self.check(c)?;
        let (_, count, p) = self
            .pending
            .take_if(|(k, _, _)| *k == key)
            .ok_or(Error::Stale)?;
        let n = match &p {
            Pending::Selection(_, files) => files.len(),
            _ => 0,
        };
        let invalid = now.monotonic >= self.expires
            || usize::from(retained) >> n != 0
            || match frame {
                Frame::Accepted => applied != count,
                Frame::Rejected => applied != 0 || retained != 0,
                Frame::Partial => true,
            };
        let accepted = frame == Frame::Accepted && !invalid;
        let ok = self
            .view
            .as_mut()
            .is_none_or(|v| v.finish(accepted, applied));
        if invalid || !ok {
            return self.retire(now);
        }
        let mut next = vec![];
        let event = match p {
            Pending::Mount => {
                if accepted {
                    self.live = true;
                } else {
                    self.close();
                }
                return Ok(Delta::default());
            }
            Pending::Selection(t, files) => {
                for (idx, f) in files.into_iter().enumerate() {
                    if retained & (1 << idx) != 0 {
                        next.push(f);
                    }
                }
                Event::Deliver(t, frame, &next)
            }
            Pending::Segment(t) => Event::Commit(t, frame),
        };
        // Once the host applied a frame, a refused publication can no
        // longer be rolled back as if the DOM were untouched.
        let d = match self.core.apply(now, c.owner, event) {
            Ok(d) => d,
            Err(_) => return self.retire(now),
        };
        if matches!(d.observation, Some(Observation::Published(_))) {
            self.roots = next.into_iter().map(Local::File).collect();
        }
        self.observe(&d);
        Ok(d)
    }
    fn retire(&mut self, now: Clock) -> Result<Delta> {
        let d = self
            .core
            .apply(now, self.caller.owner, Event::Retire)
            .map_err(Error::Refused)?;
        self.close();
        Ok(d)
    }
    pub fn deadline(&self) -> Option<u64> {
        if self.pending.is_some() {
            Some(self.expires)
        } else {
            self.core.deadline_seconds()
        }
    }
    pub fn poll(&mut self, now: Clock) -> Result<Option<Delta>> {
        if self.pending.is_some() {
            if now.monotonic >= self.expires {
                return self.retire(now).map(Some);
            }
            return Err(Error::Busy);
        }
        let d = self.core.poll(now).map_err(Error::Refused)?;
        if let Some(ref d) = d {
            self.observe(d);
        }
        Ok(d)
    }
    pub fn acknowledge_cleanup(&mut self, now: Clock, e: Event<'_>) -> Result<()> {
        if !matches!(e, Event::Dropped(_) | Event::Aborted(_)) {
            return Err(Error::Stale);
        }
        let _ = self
            .core
            .apply(now, self.caller.owner, e)
            .map_err(Error::Refused)?;
        Ok(())
    }
    pub fn close(&mut self) {
        self.closed = true;
        self.live = false;
        self.roots.clear();
        self.pending = None;
        self.view = None;
        self.core.close();
    }
}
