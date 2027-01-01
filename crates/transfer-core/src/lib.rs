//! Pure transfer decisions. Only a trusted broker can supply identity, clocks,
//! frame acknowledgements, decoded reply facts and the reviewed configuration.
//! No browser objects, file bodies, actor wire format or transport credentials.
mod config;
mod execution;
mod resources;
pub use config::*;
pub use execution::*;
pub use resources::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Denied,
    Budget,
    Unavailable,
    Protocol,
    Busy,
    Exhausted,
    Drain,
}

type Result<T> = std::result::Result<T, Refusal>;
pub type Digest = [u8; 32];

/// Host-supplied seconds. Missing wall time disables delegated grants.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Clock {
    pub monotonic: u64,
    pub unix: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Scope {
    /// Fresh, non-secret per-binding prefix. Independent of private epochs.
    pub public_namespace: u64,
    pub instance: u64,
    pub generation: u64,
    pub session: u64,
    pub policy_revision: u64,
}

/// The private slot permanently selects one actor, purpose and immutable plan.
/// The embedding supplies a fresh epoch for every new mount.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Owner {
    epoch: u64,
    scope: Scope,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ticket {
    owner: Owner,
    serial: u64,
}

impl Ticket {
    pub fn owner(self) -> Owner {
        self.owner
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    Accepted,
    Rejected,
    Partial,
}

pub enum Event<'a> {
    Pick {
        operation: &'a str,
        gesture: Gesture,
        multiple: bool,
    },
    Picked(Ticket, PickResult<'a>),
    Deliver(Ticket, Frame, &'a [File]),
    Dismiss(Ticket),
    Dropped(File),
    Save {
        operation: &'a str,
        gesture: Gesture,
        basename: &'a str,
        text: &'a str,
    },
    SaveIssued(Ticket, bool),
    Consumed(Ticket),
    Begin(&'a str),
    Stage(Ticket, Invocation<'a>),
    Finish(Ticket),
    Commit(Ticket, Frame),
    /// The committed application's encoded upload route exceeds the URL budget.
    RouteOverflow(Ticket),
    Reserve(Ticket, Authority),
    Issue(Ticket, Authority),
    Reply(Ticket, Reply<'a>),
    Cancel(Ticket),
    Resume(Ticket),
    Fault(Ticket),
    Recover(Ticket),
    Aborted(Ticket),
    Retire,
}

pub enum Command {
    Open(Ticket),
    RestoreFocus(Ticket),
    ClosePicker(Ticket),
    DiscardDescriptor(Ticket),
    Dispose(File),
    Save(Ticket),
    RevokeUrl(Ticket),
    Issue(Box<Dispatch>),
    Abort(Ticket),
    RenderRecovery(Ticket),
    Remount(Owner),
}

pub enum Observation {
    Selection(Ticket, Selection),
    Published(Ticket),
    SaveResult(Ticket, bool),
    Running(Ticket),
    AwaitingCommit(Ticket),
    Ready(Ticket),
    Reserved(Ticket),
    Settling(Ticket),
    Resumed(Ticket, Outcome),
    Recovering(Ticket),
    Recovery(Ticket, Option<Outcome>),
    Finished(Ticket),
    /// Trusted host only. Never deliver this event to a replacement actor.
    Retired(Ticket, Option<Outcome>),
}

#[derive(Default)]
#[must_use]
pub struct Delta {
    pub command: Option<Command>,
    pub observation: Option<Observation>,
}
impl Delta {
    fn observe(o: Observation) -> Self {
        Self {
            command: None,
            observation: Some(o),
        }
    }
    fn command(c: Command) -> Self {
        Self {
            command: Some(c),
            observation: None,
        }
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Usage {
    pub held: u32,
    pub bytes: u32,
    pub reads: u32,
    pub read_bytes: u32,
    pub urls: u32,
    pub controls: u32,
    pub bodies: u32,
    pub grants: u32,
    pub reservations: u32,
    pub dispatches: u32,
    pub attempted_bytes: u32,
}

struct Actor {
    rows: u64,
    attempts: BTreeMap<String, u64>,
    binding: Binding,
    spent: Usage,
    live: bool,
}

pub struct Broker {
    epoch: u64,
    mount: Limits,
    actors: BTreeMap<Owner, Actor>,
    serial: u64,
    gesture: u64,
    clock: Clock,
    closed: bool,
    picker: Option<Picker>,
    files: BTreeMap<File, Held>,
    saves: BTreeMap<Ticket, Export>,
    actions: BTreeMap<Ticket, Execution>,
    jobs: BTreeMap<Ticket, Job>,
}

impl Broker {
    pub fn new(epoch: u64, mount: Limits) -> Result<Self> {
        if epoch == 0 || !mount.valid() {
            return Err(Refusal::Denied);
        }
        Ok(Self {
            epoch,
            mount,
            actors: BTreeMap::new(),
            serial: 0,
            gesture: 0,
            clock: Clock::default(),
            closed: false,
            picker: None,
            files: BTreeMap::new(),
            saves: BTreeMap::new(),
            actions: BTreeMap::new(),
            jobs: BTreeMap::new(),
        })
    }

    pub fn bind(&mut self, scope: Scope, binding: Binding) -> Result<Owner> {
        let owner = Owner {
            epoch: self.epoch,
            scope,
        };
        if self.closed
            || self.actors.len() >= 32
            || self.actors.contains_key(&owner)
            || self.actors.keys().any(|k| {
                k.scope.instance == scope.instance
                    || k.scope.public_namespace == scope.public_namespace
            })
            || [
                scope.instance,
                scope.generation,
                scope.session,
                scope.policy_revision,
                scope.public_namespace,
            ]
            .contains(&0)
            || !binding.valid()
            || binding.mount != self.mount
        {
            return Err(Refusal::Denied);
        }
        self.actors.insert(
            owner,
            Actor {
                binding,
                spent: Usage::default(),
                rows: 0,
                attempts: BTreeMap::new(),
                live: true,
            },
        );
        Ok(owner)
    }

    fn mint(&mut self, owner: Owner) -> Result<Ticket> {
        self.serial = self.serial.checked_add(1).ok_or(Refusal::Exhausted)?;
        Ok(Ticket {
            owner,
            serial: self.serial,
        })
    }
    fn deadline(&self, seconds: u32) -> u64 {
        self.clock.monotonic.saturating_add(u64::from(seconds))
    }
    fn time(&mut self, now: Clock) -> Result<()> {
        for a in self.actions.values_mut() {
            a.observe_time(self.clock, now);
        }
        if now.monotonic < self.clock.monotonic {
            return Err(Refusal::Protocol);
        }
        self.clock = now;
        Ok(())
    }

    /// Use the actual host owner. Never obtain it from an actor-supplied token.
    /// A Drain refusal asks the host to pump timed work before retrying input.
    pub fn apply(&mut self, now: Clock, owner: Owner, event: Event<'_>) -> Result<Delta> {
        use Event::*;
        if !self.actors.contains_key(&owner) {
            return Err(Refusal::Denied);
        }
        if matches!(event, Retire) {
            return Ok(self.retire(owner));
        }
        match &event {
            Picked(t, _)
            | Deliver(t, ..)
            | Dismiss(t)
            | SaveIssued(t, _)
            | Consumed(t)
            | Stage(t, _)
            | Finish(t)
            | Commit(t, _)
            | RouteOverflow(t)
            | Reserve(t, _)
            | Issue(t, _)
            | Reply(t, _)
            | Cancel(t)
            | Resume(t)
            | Fault(t)
            | Recover(t)
            | Aborted(t)
                if t.owner != owner =>
            {
                return Err(Refusal::Denied);
            }
            Dropped(f) if f.0.owner != owner => return Err(Refusal::Denied),
            _ => (),
        }
        // The DOM may already have been mutated. A timeout must never
        // downgrade a matching partial acknowledgement to a clean rollback.
        let partial = match &event {
            Commit(t, Frame::Partial) => self.actions.get(t).is_some_and(Execution::expects_frame),
            Deliver(t, Frame::Partial, _) => self.delivering(*t),
            _ => false,
        };
        let time = self.time(now);
        if partial {
            return Ok(self.retire(owner));
        }
        time?;
        if let Dropped(f) = event {
            return Ok(self.dropped(f));
        }
        if let Aborted(t) = event {
            return Ok(self.aborted(t));
        }
        if self.closed || !self.actors[&owner].live {
            return Err(Refusal::Denied);
        }
        if self.due() {
            return Err(Refusal::Drain);
        }
        match event {
            Pick {
                operation,
                gesture,
                multiple,
            } => self.pick(owner, operation, gesture, multiple),
            Picked(t, result) => self.picked(t, result),
            Deliver(t, frame, files) => self.deliver(t, frame, files),
            Dismiss(t) => Ok(self.dismiss(t)),
            Save {
                operation,
                gesture,
                basename,
                text,
            } => self.save(owner, operation, gesture, basename, text),
            SaveIssued(t, issued) => Ok(self.saved(t, issued)),
            Consumed(t) => Ok(self.consume(t)),
            Begin(action) => self.begin(owner, action),
            other => self.execute(other),
        }
    }

    fn due(&self) -> bool {
        self.jobs.values().any(|j| j.timed_out(self.clock))
            || self
                .picker
                .as_ref()
                .is_some_and(|p| p.until <= self.clock.monotonic)
            || self.actions.values().any(|a| a.expired(self.clock))
    }

    pub fn close(&mut self) {
        self.closed = true;
        for a in self.actors.values_mut() {
            a.live = false
        }
        for f in self.files.values_mut() {
            if f.state != FileState::Dropping {
                f.state = FileState::Retiring
            }
        }
        for j in self.jobs.values_mut() {
            j.cancel()
        }
    }

    fn retire(&mut self, owner: Owner) -> Delta {
        if let Some(actor) = self.actors.get_mut(&owner)
            && actor.live
        {
            actor.live = false;
            for (f, held) in &mut self.files {
                if f.0.owner == owner && held.state != FileState::Dropping {
                    held.state = FileState::Retiring
                }
            }
            for (t, j) in &mut self.jobs {
                if t.owner == owner {
                    j.cancel()
                }
            }
            return Delta::command(Command::Remount(owner));
        }
        Delta::default()
    }

    /// Earliest monotonic wake after draining. Also poll on wall-clock changes.
    pub fn deadline_seconds(&self) -> Option<u64> {
        self.saves
            .values()
            .map(|s| s.until)
            .chain(self.execution_deadline())
            .min()
    }
    /// Object URL maintenance cannot invalidate an independent render or
    /// swallow an in-time reply. Expired URLs remain charged until polled.
    pub fn execution_deadline(&self) -> Option<u64> {
        self.picker
            .iter()
            .map(|p| p.until)
            .chain(self.actions.values().map(Execution::deadline))
            .chain(self.jobs.values().filter_map(Job::deadline))
            .min()
    }

    /// Drain to None after each transition and on timers. One bounded output
    /// per call, with no recursive callbacks or unbounded cleanup queue.
    pub fn poll(&mut self, now: Clock) -> Result<Option<Delta>> {
        self.time(now)?;
        if let Some(p) = &self.picker
            && (!self.actors[&p.ticket.owner].live || p.until <= now.monotonic)
        {
            return Ok(Some(self.expire_picker()));
        }
        if let Some(delta) = self.poll_execution()? {
            return Ok(Some(delta));
        }
        if let Some((&t, _)) = self
            .saves
            .iter()
            .find(|(t, s)| !self.actors[&t.owner].live || s.until <= now.monotonic)
        {
            return Ok(Some(self.expire_save(t)));
        }
        if let Some((&file, held)) = self.files.iter_mut().find(|(file, h)| {
            h.state == FileState::Retiring && !self.jobs.values().any(|j| j.file == Some(**file))
        }) {
            held.state = FileState::Dropping;
            return Ok(Some(Delta::command(Command::Dispose(file))));
        }
        Ok(None)
    }

    /// Derived gauges have a single source of truth. Only irreversible charges
    /// are counters. Both budgets are checked before publishing any mutation.
    pub fn usage(&self, owner: Option<Owner>) -> Usage {
        let include = |o: Owner| owner.is_none_or(|k| k == o);
        let mut used = Usage::default();
        for (o, a) in &self.actors {
            if include(*o) {
                used.read_bytes += a.spent.read_bytes;
                used.dispatches += a.spent.dispatches;
                used.attempted_bytes += a.spent.attempted_bytes;
            }
        }
        for (f, h) in &self.files {
            if include(f.0.owner) {
                used.held += 1;
                used.bytes += h.bytes
            }
        }
        used.urls = self.saves.keys().filter(|t| include(t.owner)).count() as u32;
        for (t, a) in &self.actions {
            if include(t.owner) {
                a.account(&mut used)
            }
        }
        for (t, j) in &self.jobs {
            if include(t.owner) {
                j.kind.account(&mut used)
            }
        }
        used
    }
    fn capacity(&self, owner: Owner, f: impl Fn(Usage, Limits) -> bool) -> Result<()> {
        if f(self.usage(Some(owner)), self.actors[&owner].binding.limits)
            && f(self.usage(None), self.mount)
        {
            Ok(())
        } else {
            Err(Refusal::Budget)
        }
    }
}
