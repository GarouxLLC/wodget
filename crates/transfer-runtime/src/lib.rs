//! Private, opt-in transfer handshake. This host API is never an actor import.
//! A portable view and opaque local roots commit under one synchronous frame.
use transfer_core::*;
#[cfg(any(target_arch = "wasm32", test))]
mod abi;
mod author;
#[cfg(any(target_arch = "wasm32", test))]
mod local;
#[cfg(not(target_arch = "wasm32"))]
mod lower;
mod package;
mod picker;
mod transport;
use author::{State, Suspension, Value};
pub use picker::{Capacity, Selected, display_name};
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
    pub text: String,
}

enum Pending {
    Mount,
    Selection(Ticket, Vec<File>, Vec<(File, Selected)>),
    Notice,
    Segment(Ticket, Option<Suspension>),
}
struct CandidateFrame {
    key: Key,
    count: u32,
    kind: Pending,
    state: State,
}
pub struct Turn {
    pub delta: Delta,
    pub batch: Option<Batch>,
    /// Trusted observer evidence retained even when staging consumes Resumed.
    pub settled: Option<Outcome>,
}
impl Turn {
    fn plain(delta: Delta) -> Self {
        Self {
            delta,
            batch: None,
            settled: None,
        }
    }
}
pub enum Response<'a> {
    Read(&'a str),
    UploadId(&'a str),
}
pub struct Session {
    program: author::Program,
    state: State,
    executing: bool,
    picker: Option<Ticket>,
    saved: Option<Suspension>,
    response: Option<Value>,
    core: Broker,
    caller: Caller,
    view: Option<view::Renderer>,
    serial: u64,
    pending: Option<CandidateFrame>,
    live: bool,
    expires: u64,
    roots: Vec<Local>,
    selected: Vec<(File, Selected)>,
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
            program,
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
                state: program.init()?,
                program,
                executing: false,
                picker: None,
                saved: None,
                response: None,
                core,
                caller,
                view,
                serial: 0,
                pending: None,
                live: false,
                expires: 0,
                roots: vec![],
                selected: vec![],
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
        self.prepare(Pending::Mount, self.state.clone(), now)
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

    pub fn text(&self, c: Caller) -> Result<String> {
        self.check(c)?;
        self.program
            .project(&self.state, self.saved.as_ref().map(|v| v.action.as_str()))
    }
    pub fn invocation(&self, c: Caller) -> Result<Invocation<'_>> {
        self.check(c)?;
        self.saved
            .as_ref()
            .map(Suspension::invocation)
            .ok_or(Error::Stale)
    }
    pub fn usage(&self) -> Usage {
        self.core.usage(None)
    }
    fn prepare(&mut self, kind: Pending, state: State, now: Clock) -> Result<Batch> {
        let serial = self
            .serial
            .checked_add(1)
            .filter(|n| *n < (1 << 53))
            .ok_or(Error::Closed)?;
        let waiting = match &kind {
            Pending::Segment(_, s) => s.as_ref(),
            _ => self.saved.as_ref(),
        };
        let text = self
            .program
            .project(&state, waiting.map(|v| v.action.as_str()))?;

        let (bytes, count) = match &mut self.view {
            Some(v) => v.prepare(&text, matches!(kind, Pending::Mount))?,
            None => (vec![], 1),
        };
        self.serial = serial;
        // Terminal notices own no broker permit. A second overdue timer
        // must not invalidate an immediate notice acknowledgement.
        self.expires = now.monotonic.saturating_add(120);
        if !matches!(kind, Pending::Notice) {
            self.expires = self
                .expires
                .min(self.core.execution_deadline().unwrap_or(u64::MAX));
        }
        let key = Key {
            caller: self.caller,
            serial,
        };
        self.pending = Some(CandidateFrame {
            key,
            count,
            kind,
            state,
        });
        Ok(Batch {
            key,
            count,
            bytes,
            text,
        })
    }
    fn apply(&mut self, now: Clock, event: Event<'_>) -> Result<Delta> {
        let d = self
            .core
            .apply(now, self.caller.owner, event)
            .map_err(Error::Refused)?;
        self.observe(&d);
        Ok(d)
    }
    /// Picker arguments are taken from the checked activation expression.
    pub fn choose(&mut self, c: Caller, now: Clock, gesture: Gesture) -> Result<Turn> {
        self.check(c)?;
        let op = self.program.picker.clone();
        self.turn(
            c,
            now,
            Event::Pick {
                operation: &op,
                gesture,
                multiple: self.program.multiple,
            },
        )
    }
    /// Only host facts and named checked clicks enter. The interpreter alone
    /// supplies Stage, Finish, Deliver and Commit.
    pub fn turn(&mut self, c: Caller, now: Clock, e: Event<'_>) -> Result<Turn> {
        self.check(c)?;
        if !self.live || self.pending.is_some() {
            return Err(Error::Busy);
        }
        match e {
            Event::Pick { .. } => self.picker_enabled()?,
            Event::Begin(name) => {
                if self.executing {
                    return Err(Error::Busy);
                }
                self.program.enabled(
                    self.program.clicks.get(name).ok_or(Error::Stale)?,
                    &self.state,
                    None,
                )?;
            }
            Event::Picked(..)
            | Event::Dismiss(_)
            | Event::Resume(_)
            | Event::Cancel(_)
            | Event::Reserve(..)
            | Event::Issue(..)
            | Event::Fault(_)
            | Event::Recover(_)
            | Event::Reply(_, Reply::Rejected | Reply::Lost | Reply::Malformed) => (),
            _ => return Err(Error::Stale),
        }
        let action = if let Event::Begin(name) = e {
            Some(name)
        } else {
            None
        };
        let delta = self.apply(now, e)?;
        self.drive(now, delta, action.map(|name| (name, State::new(), None)))
    }
    /// Synthetic T1.4 success adapter. Derive evidence from the actual typed
    /// response, and never attach it to a stale or unrelated ticket.
    pub fn reply(
        &mut self,
        c: Caller,
        now: Clock,
        t: Ticket,
        status: u16,
        response: Response<'_>,
    ) -> Result<Turn> {
        self.check(c)?;
        if !self.live || self.pending.is_some() {
            return Err(Error::Busy);
        }
        let saved = self.saved.as_ref().ok_or(Error::Stale)?;
        let read = self.program.read.as_ref() == Some(&saved.operation);
        let (value, bytes, evidence) = match response {
            Response::Read(v) if read && v.len() <= 65536 => (
                Value::Text(v.into()),
                v.len() as u32,
                Evidence::Text {
                    utf8: v.len() as u32,
                    utf16: v.encode_utf16().count() as u32,
                },
            ),
            Response::UploadId(v) if !read && v.len() <= 32768 => (
                Value::Record(State::from([("id".into(), Value::Text(v.into()))])),
                serde_json::json!({"id":v}).to_string().len() as u32,
                Evidence::Portable,
            ),
            _ => return self.turn(c, now, Event::Reply(t, Reply::Malformed)),
        };
        let d = self.apply(
            now,
            Event::Reply(
                t,
                Reply::Success {
                    status,
                    bytes,
                    evidence,
                },
            ),
        )?;
        if matches!(d.observation, Some(Observation::Settling(_))) {
            self.response = Some(value);
        }
        Ok(Turn::plain(d))
    }
    fn drive(
        &mut self,
        now: Clock,
        mut delta: Delta,
        action: Option<(&str, State, Option<File>)>,
    ) -> Result<Turn> {
        let mut state = self.state.clone();
        let mut settled = None;
        let pending = match &delta.observation {
            Some(Observation::Selection(t, out)) => {
                if self
                    .program
                    .select(
                        &mut state,
                        out,
                        self.saved.as_ref().map(|v| v.action.as_str()),
                    )
                    .is_err()
                {
                    return self.reject(now, delta, settled);
                }
                match out {
                    Selection::Candidate(rows) => Pending::Selection(
                        *t,
                        rows.iter()
                            .map(|r| r.file)
                            .filter(|f| state.values().any(|v| v.holds(*f)))
                            .collect(),
                        rows.iter().map(|r| (r.file, Selected::from(r))).collect(),
                    ),
                    _ => Pending::Notice,
                }
            }
            Some(Observation::Running(t) | Observation::Resumed(t, _)) => {
                let t = *t;
                let result = if let Some(Observation::Resumed(_, out)) = delta.observation {
                    settled = Some(out);
                    self.saved.take().ok_or(Error::Stale).and_then(|s| {
                        self.program
                            .resume(&mut state, s, out, self.response.take())
                    })
                } else {
                    let (name, env, expected) = action.ok_or(Error::Stale)?;
                    let mut next = self.program.start(&mut state, name, env, None);
                    if let Some(file) = expected {
                        let Ok(Some(op)) = &mut next else {
                            return self.fault(now, t, settled);
                        };
                        if op.file != file || Some(&op.operation) != self.program.release.as_ref() {
                            return self.fault(now, t, settled);
                        }
                        op.removal = Some(file);
                    }
                    next
                };
                let Ok(saved) = result else {
                    return self.fault(now, t, settled);
                };
                let event = match &saved {
                    Some(s) => Event::Stage(t, s.invocation()),
                    None => Event::Finish(t),
                };
                let Ok(d) = self.apply(now, event) else {
                    return self.fault(now, t, settled);
                };
                delta = d;
                let Some(Observation::AwaitingCommit(k)) = delta.observation else {
                    return Ok(Turn {
                        delta,
                        batch: None,
                        settled,
                    });
                };
                Pending::Segment(k, saved)
            }
            Some(Observation::Recovery(t, last)) => {
                settled = *last;
                Pending::Segment(*t, None)
            }
            _ => return Ok(Turn::plain(delta)),
        };
        match self.prepare(pending, state, now) {
            Ok(batch) => Ok(Turn {
                delta,
                batch: Some(batch),
                settled,
            }),
            Err(Error::Closed) => Ok(Turn {
                delta: self.retire(now)?,
                batch: None,
                settled,
            }),
            Err(_) => self.reject(now, delta, settled),
        }
    }
    fn fault(&mut self, now: Clock, t: Ticket, settled: Option<Outcome>) -> Result<Turn> {
        let delta = self
            .apply(now, Event::Fault(t))
            .or_else(|_| self.retire(now))?;
        Ok(Turn {
            delta,
            batch: None,
            settled,
        })
    }
    fn reject(&mut self, now: Clock, d: Delta, settled: Option<Outcome>) -> Result<Turn> {
        let event = match d.observation {
            Some(Observation::Selection(t, Selection::Candidate(_))) => {
                Event::Deliver(t, Frame::Rejected, &[])
            }
            Some(Observation::AwaitingCommit(t) | Observation::Recovery(t, _)) => {
                Event::Commit(t, Frame::Rejected)
            }
            _ => return Ok(Turn::plain(d)),
        };
        let delta = self.apply(now, event).or_else(|_| self.retire(now))?;
        Ok(Turn {
            delta,
            batch: None,
            settled,
        })
    }
    fn observe(&mut self, d: &Delta) {
        if let Some(Command::Open(ticket)) = d.command {
            self.picker = Some(ticket);
        } else if matches!(d.command, Some(Command::ClosePicker(_)))
            || matches!(d.observation, Some(Observation::Selection(..)))
        {
            self.picker = None;
        }
        match d.observation {
            Some(Observation::Running(_)) => self.executing = true,
            Some(Observation::Finished(_) | Observation::Retired(..)) => self.executing = false,
            _ => (),
        }
        if matches!(d.command, Some(Command::Remount(_))) {
            self.close();
        }
        if matches!(
            d.observation,
            Some(Observation::Recovering(_) | Observation::Finished(_) | Observation::Retired(..))
        ) {
            self.saved = None;
            self.response = None;
        }
        self.selected
            .retain(|(f, _)| self.core.live(self.caller.owner, *f));
        self.roots
            .retain(|Local::File(f)| self.core.live(self.caller.owner, *f));
    }
    pub fn finish(
        &mut self,
        c: Caller,
        now: Clock,
        key: Key,
        frame: Frame,
        applied: u32,
    ) -> Result<Delta> {
        self.check(c)?;
        let CandidateFrame {
            count, kind, state, ..
        } = self.pending.take_if(|v| v.key == key).ok_or(Error::Stale)?;
        let invalid = now.monotonic >= self.expires
            || match frame {
                Frame::Accepted => applied != count,
                Frame::Rejected => applied != 0,
                Frame::Partial => true,
            };
        let accepted = frame == Frame::Accepted && !invalid;
        if invalid
            || !self
                .view
                .as_mut()
                .is_none_or(|v| v.finish(accepted, applied))
        {
            return self.retire(now);
        }
        let delta = match kind {
            Pending::Mount => {
                if accepted {
                    self.live = true;
                } else {
                    self.close();
                }
                return Ok(Delta::default());
            }
            Pending::Notice => Delta::default(),
            Pending::Selection(t, files, mut rows) => {
                let Ok(d) = self.apply(now, Event::Deliver(t, frame, &files)) else {
                    return self.retire(now);
                };
                if accepted {
                    if !matches!(d.observation, Some(Observation::Published(_))) {
                        return self.retire(now);
                    }
                    rows.retain(|(f, _)| files.contains(f));
                    self.selected = rows;
                    self.roots = files.into_iter().map(Local::File).collect();
                }
                d
            }
            Pending::Segment(t, saved) => {
                let Ok(d) = self.apply(now, Event::Commit(t, frame)) else {
                    return self.retire(now);
                };
                if accepted && !self.closed {
                    self.saved = saved;
                }
                d
            }
        };
        if accepted && !self.closed {
            self.state = state;
        }
        Ok(delta)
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
    pub fn poll(&mut self, now: Clock) -> Result<Option<Turn>> {
        if self.pending.is_some() {
            if now.monotonic >= self.expires {
                return self.retire(now).map(Turn::plain).map(Some);
            }
            return Err(Error::Busy);
        }
        let d = self.core.poll(now).map_err(Error::Refused)?;
        if let Some(ref d) = d {
            self.observe(d);
        }
        d.map(|d| self.drive(now, d, None)).transpose()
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
        self.picker = None;
        self.executing = false;
        self.live = false;
        self.roots.clear();
        self.selected.clear();
        self.state.clear();
        self.saved = None;
        self.response = None;
        self.pending = None;
        self.view = None;
        self.core.close();
    }
}
