use super::*;

pub struct Invocation<'a> {
    pub operation: &'a str,
    pub file: Option<File>,
    /// Identity of the immutable, checked portable arguments in the broker.
    pub context: Digest,
    pub argument_bytes: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Authority {
    /// Complete encoded request body, including any broker-added metadata.
    pub request_bytes: u32,
    pub plan: Digest,
    pub step: Digest,
    pub context: Digest,
}

pub struct Dispatch {
    pub ticket: Ticket,
    pub attempt: Ticket,
    pub operation: String,
    pub kind: Kind,
    pub file: Option<File>,
    pub authority: Authority,
    pub until: u64,
    /// Reference into the trusted host's private table. Never an actor value.
    pub prepared: Option<Ticket>,
}

/// A decoded private fact. The broker holds the URL outside this machine.
/// The target digest covers the approved storage origin, staging prefix,
/// headers, disclosure and credential rules. Only a single key segment varies.
pub struct Descriptor<'a> {
    pub request_id: String,
    pub prepare: Ticket,
    pub target: Digest,
    pub key: &'a str,
    pub bytes: u32,
    pub expires_unix: u64,
}

pub enum Evidence<'a> {
    Prepared(Descriptor<'a>),
    Stored,
    Portable,
    /// Evidence of a strict complete UTF-8 decode by the trusted adapter.
    Text {
        utf8: u32,
        utf16: u32,
    },
}
pub enum Reply<'a> {
    Success {
        status: u16,
        bytes: u32,
        evidence: Evidence<'a>,
    },
    Rejected,
    Malformed,
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Returned,
    Cancelled,
    Failed(Refusal),
    Unknown(Correlation),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Correlation(u64, usize, u64);
impl Correlation {
    pub fn public_id(self) -> String {
        format!("request-{}-{}-{}", self.0, self.1, self.2)
    }
}

/// Shared certainty decision, also used by the ordinary settled path.
#[derive(PartialEq, Eq)]
pub enum Disposition {
    Unknown,
    Cancelled,
    Failed,
}
pub fn classify(mutation: bool, dispatched: bool, refused: bool, cancelled: bool) -> Disposition {
    if mutation && dispatched && !refused {
        Disposition::Unknown
    } else if cancelled && !refused {
        Disposition::Cancelled
    } else {
        Disposition::Failed
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Running,
    Awaiting,
    Finishing,
    Ready,
    Reserved,
    Issued,
    Settling,
    Recovering,
    Rendering,
}
use Phase::*;

#[derive(Clone)]
struct Grant {
    prepare: Ticket,
    wall: u64,
    monotonic: u64,
}
#[derive(Clone)]
struct Intent {
    refusal: Option<Refusal>,
    bad_clock: bool,
    correlation: Correlation,
    reserved_bytes: Option<u32>,
    arguments: u32,
    operation: String,
    file: Option<File>,
    context: Digest,
    index: usize,
    kind: Kind,
    delegated: bool,
    prior_write: bool,
    attempt: Ticket,
    grant: Option<Grant>,
    revoked: bool,
}

#[derive(Clone)]
pub(super) struct Execution {
    uploaded: bool,
    action: String,
    phase: Phase,
    intent: Option<Intent>,
    last: Option<Outcome>,
    until: u64,
}

#[derive(PartialEq, Eq)]
enum JobState {
    Active,
    Pending,
    Aborting,
}
pub(super) struct Job {
    pub kind: Kind,
    pub file: Option<File>,
    state: JobState,
    until: u64,
}

impl Job {
    pub(super) fn deadline(&self) -> Option<u64> {
        // Pending aborts are drained immediately. Their old network deadline
        // cannot also be the deadline for the settled continuation's frame.
        (self.state != JobState::Pending).then_some(self.until)
    }
    pub(super) fn timed_out(&self, clock: Clock) -> bool {
        self.state == JobState::Active && self.until <= clock.monotonic
    }
    pub(super) fn cancel(&mut self) {
        if self.state == JobState::Active {
            self.state = JobState::Pending
        }
    }
}

impl Execution {
    pub(super) fn expects_frame(&self) -> bool {
        matches!(self.phase, Awaiting | Finishing | Rendering)
    }
    pub(super) fn deadline(&self) -> u64 {
        self.intent
            .as_ref()
            .and_then(|i| i.grant.as_ref())
            .map_or(self.until, |g| self.until.min(g.monotonic))
    }
    // Observing expiry or a bad clock permanently burns a live descriptor,
    // even if the caller supplies a different wall time on its next poll.
    pub(super) fn observe_time(&mut self, previous: Clock, now: Clock) {
        if self.phase == Issued
            && self.intent().kind == Kind::Prepare
            && (now.monotonic < previous.monotonic
                || now.unix.is_none()
                || now.unix < previous.unix)
        {
            self.intent_mut().bad_clock = true;
        }
        if let Some(g) = self.intent.as_mut().and_then(|i| i.grant.as_mut())
            && (now.monotonic < previous.monotonic
                || now.unix < previous.unix
                || now.unix.is_none_or(|wall| wall >= g.wall))
        {
            g.monotonic = 0;
        }
    }
    fn discard(&mut self, observation: Observation) -> Delta {
        let command = self
            .intent
            .take()
            .and_then(|i| i.grant)
            .map(|g| Command::DiscardDescriptor(g.prepare));
        Delta {
            command,
            observation: Some(observation),
        }
    }
    pub(super) fn expired(&self, clock: Clock) -> bool {
        self.until <= clock.monotonic
            || self.intent.as_ref().is_some_and(|i| {
                i.revoked
                    || i.grant.as_ref().is_some_and(|g| {
                        clock.monotonic >= g.monotonic || clock.unix.is_none_or(|v| v >= g.wall)
                    })
            })
    }
    pub(super) fn invalidate(&mut self, file: File) {
        if let Some(i) = &mut self.intent
            && i.file == Some(file)
            && i.refusal.is_none()
        {
            i.revoked = true
        }
    }
    pub(super) fn account(&self, u: &mut Usage) {
        if let Some(i) = &self.intent {
            if i.refusal.is_some() {
                return;
            }
            if i.delegated {
                u.reservations += 1;
                if i.kind == Kind::Prepare || i.grant.is_some() {
                    u.grants += 1
                }
            }
            if matches!(self.phase, Awaiting | Reserved) || self.phase == Ready && i.index == 0 {
                i.kind.account(u);
            }
        }
    }
    fn intent(&self) -> &Intent {
        self.intent.as_ref().expect("parked continuation")
    }
    fn intent_mut(&mut self) -> &mut Intent {
        self.intent.as_mut().expect("parked continuation")
    }
    fn uncertain(&self) -> Option<Outcome> {
        let i = self.intent.as_ref()?;
        (i.prior_write || self.phase == Issued && i.kind.writes()).then_some(i.unknown())
    }
}

impl Intent {
    fn unknown(&self) -> Outcome {
        Outcome::Unknown(self.correlation)
    }
    fn step<'a>(&self, b: &'a Binding) -> Option<&'a Step> {
        b.network
            .get(&self.operation)
            .map(|steps| &steps[self.index])
    }
}

impl Broker {
    /// Only prepare and confirm may project the public ID to a provider.
    pub fn request_id(&self, t: Ticket) -> Option<String> {
        let a = self.actions.get(&t)?;
        let i = a.intent.as_ref()?;
        (self.actors[&t.owner].live
            && matches!(a.phase, Ready | Reserved | Issued)
            && matches!(i.kind, Kind::Prepare | Kind::Confirm))
        .then(|| i.correlation.public_id())
    }
    pub fn pending(&self, owner: Owner, action: &str) -> bool {
        self.actors.get(&owner).is_some_and(|a| a.live)
            && self.actions.iter().any(|(t, a)| {
                t.owner == owner
                    && a.action == action
                    && !matches!(a.phase, Finishing | Recovering | Rendering)
            })
    }

    pub(super) fn begin(&mut self, o: Owner, name: &str) -> Result<Delta> {
        let b = &self.actors[&o].binding;
        if !b.actions.contains_key(name) {
            return Err(Refusal::Denied);
        }
        if self
            .actions
            .iter()
            .any(|(t, a)| t.owner == o && a.action == name)
            || self.actions.len() >= 64
        {
            return Err(Refusal::Busy);
        }
        let t = self.mint(o)?;
        self.actions.insert(
            t,
            Execution {
                action: name.into(),
                uploaded: false,
                phase: Running,
                intent: None,
                last: None,
                until: self.deadline(120),
            },
        );
        Ok(Delta::observe(Observation::Running(t)))
    }

    fn stage(&self, o: Owner, action: &str, v: Invocation<'_>) -> Result<Intent> {
        let b = &self.actors[&o].binding;
        if !b.actions[action].iter().any(|op| op == v.operation) {
            return Err(Refusal::Denied);
        }
        let (kind, request) = if let Some(steps) = b.network.get(v.operation) {
            (steps[0].kind, steps[0].request_bytes)
        } else if b.read.as_ref().is_some_and(|r| r.operation == v.operation) {
            (Kind::Read, 0)
        } else if b.release.as_deref() == Some(v.operation) {
            (Kind::Release, 0)
        } else {
            return Err(Refusal::Denied);
        };
        let upload = matches!(kind, Kind::Direct | Kind::Prepare);
        let argument_limit = if kind == Kind::Direct {
            32768
        } else {
            request.min(32768)
        };
        if kind.file() != v.file.is_some() || (!upload && v.argument_bytes > argument_limit) {
            return Err(Refusal::Denied);
        }
        if let Some(f) = v.file
            && (f.0.owner != o
                || self
                    .files
                    .get(&f)
                    .is_some_and(|h| h.state == FileState::Candidate))
        {
            return Err(Refusal::Denied);
        }
        let mut i = Intent {
            refusal: None,
            bad_clock: false,
            correlation: Correlation(o.scope.public_namespace, 0, 0),
            reserved_bytes: None,
            arguments: v.argument_bytes,
            operation: v.operation.into(),
            file: v.file,
            context: v.context,
            index: 0,
            kind,
            delegated: kind == Kind::Prepare,
            prior_write: false,
            attempt: Ticket {
                owner: o,
                serial: 0,
            },
            grant: None,
            revoked: false,
        };
        // A legitimate but unavailable operation still commits the caller's
        // segment and resumes its settled continuation. Reserve nothing.
        i.refusal = if kind != Kind::Release && i.file.is_some_and(|f| !self.live(o, f)) {
            Some(Refusal::Unavailable)
        } else if v.argument_bytes > argument_limit {
            Some(Refusal::Budget)
        } else {
            self.check_capacity(o, &i, true).err()
        };
        Ok(i)
    }

    fn check_capacity(&self, o: Owner, i: &Intent, acquire: bool) -> Result<()> {
        if i.kind == Kind::Release {
            return Ok(());
        }
        let b = &self.actors[&o].binding;
        let bytes = i.file.map_or(0, |f| self.files[&f].bytes);
        if i.kind == Kind::Read && bytes > b.read.as_ref().unwrap().file_bytes
            || i.kind.body() && bytes > i.step(b).unwrap().request_bytes
        {
            return Err(Refusal::Budget);
        }
        self.capacity(o, |mut u, l| {
            if acquire {
                i.kind.account(&mut u);
                if i.kind == Kind::Prepare {
                    u.grants += 1;
                    u.reservations += 1;
                }
            }
            u.controls <= l.controls
                && u.bodies <= l.bodies
                && u.reads <= l.reads
                && u.grants <= l.grants
                && u.reservations <= l.reservations
                && (i.kind != Kind::Read || u.read_bytes + bytes <= l.read_bytes)
                && (!(i.kind.body() || i.kind == Kind::Prepare)
                    || (u.dispatches < l.dispatches
                        && u.attempted_bytes + bytes <= l.attempted_bytes))
        })
    }

    fn authorize(&self, o: Owner, i: &Intent, guard: Authority, acquire: bool) -> Result<()> {
        let b = &self.actors[&o].binding;
        let step = i.step(b);
        if i.kind == Kind::Prepare && self.clock.unix.is_none() {
            return Err(Refusal::Unavailable);
        }
        if guard.plan != b.plan
            || guard.context != i.context
            || guard.step != step.map_or(b.plan, |s| s.fingerprint)
            || i.reserved_bytes.is_some_and(|n| n != guard.request_bytes)
            || i.revoked
            || i.file.is_some_and(|f| !self.live(o, f))
            || (i.kind == Kind::Put) != i.grant.is_some()
        {
            return Err(Refusal::Denied);
        }
        let bytes = guard.request_bytes;
        let matches = match i.kind {
            Kind::Direct | Kind::Put => bytes == self.files[&i.file.unwrap()].bytes,
            Kind::Prepare | Kind::Mutation | Kind::Query => bytes >= i.arguments.max(2),
            Kind::Confirm => bytes >= 32 + i.correlation.public_id().len() as u32,
            Kind::Read | Kind::Release => bytes == 0,
        };
        if !matches || step.is_some_and(|s| bytes > s.request_bytes) {
            return Err(Refusal::Budget);
        }
        self.check_capacity(o, i, acquire)
    }

    fn issue(&mut self, t: Ticket, a: &mut Execution, authority: Authority) -> Dispatch {
        let b = &self.actors[&t.owner].binding;
        let i = a.intent();
        let timeout = i
            .step(b)
            .map_or_else(|| b.read.as_ref().unwrap().timeout, |s| s.timeout);
        a.phase = Issued;
        let until = a.until.min(self.deadline(timeout));
        let i = a.intent_mut();
        let bytes = i.file.map_or(0, |f| self.files[&f].bytes);
        let u = &mut self.actors.get_mut(&t.owner).unwrap().spent;
        if i.kind.body() {
            u.dispatches += 1;
            u.attempted_bytes += bytes;
        }
        if i.kind == Kind::Read {
            u.read_bytes += bytes;
        }
        self.jobs.insert(
            t,
            Job {
                kind: i.kind,
                file: i.file,
                state: JobState::Active,
                until,
            },
        );
        Dispatch {
            ticket: t,
            attempt: i.attempt,
            operation: i.operation.clone(),
            kind: i.kind,
            file: if i.kind.body() || i.kind == Kind::Read {
                i.file
            } else {
                None
            },
            authority,
            until,
            prepared: i.grant.take().map(|g| g.prepare),
        }
    }

    fn success(
        &self,
        t: Ticket,
        i: &mut Intent,
        status: u16,
        bytes: u32,
        evidence: Evidence<'_>,
    ) -> Result<bool> {
        let b = &self.actors[&t.owner].binding;
        if i.kind == Kind::Read {
            let r = b.read.as_ref().unwrap();
            return match evidence {
                Evidence::Text { utf8, utf16 }
                    if status == 0
                        && bytes == self.files[&i.file.unwrap()].bytes
                        && utf8 <= r.max_bytes
                        && (bytes == utf8 || utf8.checked_add(3) == Some(bytes))
                        && utf16 <= utf8
                        && r.max_units.is_none_or(|max| utf16 <= max) =>
                {
                    Ok(true)
                }
                _ => Err(Refusal::Protocol),
            };
        }
        let step = i.step(b).unwrap();
        if bytes > step.response_bytes || !step.statuses.contains(&status) {
            return Err(Refusal::Protocol);
        }
        match (step.kind, evidence) {
            (Kind::Direct | Kind::Confirm | Kind::Query | Kind::Mutation, Evidence::Portable) => {
                return Ok(true);
            }
            (Kind::Prepare, Evidence::Prepared(d)) => {
                let wall = self.clock.unix.ok_or(Refusal::Unavailable)?;
                let remaining = d.expires_unix.checked_sub(wall).ok_or(Refusal::Protocol)?;
                if i.bad_clock
                    || d.prepare != t
                    || d.request_id != i.correlation.public_id()
                    || d.bytes != self.files[&i.file.unwrap()].bytes
                    || d.target != b.network[&i.operation][1].fingerprint
                    || d.key.is_empty()
                    || d.key.len() > 128
                    || !d
                        .key
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                    || remaining == 0
                    || remaining > u64::from(b.grant_seconds)
                {
                    return Err(Refusal::Protocol);
                }
                i.grant = Some(Grant {
                    prepare: t,
                    wall: d.expires_unix,
                    monotonic: self.deadline(remaining as u32),
                });
            }
            (Kind::Put, Evidence::Stored) => (),
            _ => return Err(Refusal::Protocol),
        }
        i.prior_write = true;
        i.reserved_bytes = None;
        i.index += 1;
        i.kind = i.step(b).unwrap().kind;
        Ok(false)
    }

    fn stop(
        &mut self,
        t: Ticket,
        a: &mut Execution,
        reason: Refusal,
        cancel: bool,
        refused: bool,
    ) -> Outcome {
        if let Some(j) = self.jobs.get_mut(&t) {
            j.cancel()
        }
        let i = a.intent();
        let exchange = classify(i.kind.writes(), a.phase == Issued, refused, cancel);
        if i.prior_write || exchange == Disposition::Unknown {
            i.unknown()
        } else if exchange == Disposition::Cancelled {
            Outcome::Cancelled
        } else {
            Outcome::Failed(reason)
        }
    }

    fn settle(&self, a: &mut Execution, outcome: Outcome, next: Ticket) -> Delta {
        a.phase = Settling;
        a.until = self.deadline(120);
        a.last = Some(outcome);
        a.discard(Observation::Settling(next))
    }

    fn recover(&mut self, t: Ticket, a: &mut Execution, next: Ticket) -> Delta {
        if let Some(job) = self.jobs.get_mut(&t) {
            job.cancel()
        }
        a.last = a
            .uncertain()
            .or(a.last)
            .or(Some(Outcome::Failed(Refusal::Unavailable)));
        a.until = self.deadline(120);
        a.phase = Recovering;
        a.discard(Observation::Recovering(next))
    }

    pub(super) fn execute(&mut self, event: Event<'_>) -> Result<Delta> {
        use Event::*;
        let t = match &event {
            Stage(t, _)
            | Finish(t)
            | Commit(t, _)
            | RouteOverflow(t)
            | Reserve(t, _)
            | Issue(t, _)
            | Reply(t, _)
            | Cancel(t)
            | Resume(t)
            | Fault(t)
            | Recover(t) => *t,
            _ => return Err(Refusal::Denied),
        };
        let Some(mut a) = self.actions.get(&t).cloned() else {
            return Ok(Delta::default());
        };
        // Every transition rotates the token. A wrong phase or rejected input
        // doesn't consume the live predecessor or publish staged state.
        let Some(serial) = self.serial.checked_add(1) else {
            return Ok(self.retire(t.owner));
        };
        let next = Ticket {
            owner: t.owner,
            serial,
        };
        let d = match (a.phase, event) {
            (Running, Stage(_, v)) => {
                if a.uploaded
                    && self.actors[&t.owner]
                        .binding
                        .network
                        .get(v.operation)
                        .is_some_and(|steps| matches!(steps[0].kind, Kind::Prepare | Kind::Direct))
                {
                    return Err(Refusal::Denied);
                }
                a.intent = Some(self.stage(t.owner, &a.action, v)?);
                a.phase = Awaiting;
                let b = &self.actors[&t.owner].binding;
                let seconds = if a.intent().kind == Kind::Read {
                    b.read.as_ref().unwrap().timeout
                } else {
                    b.attempt_seconds
                };
                a.until = self.deadline(seconds);
                Delta::observe(Observation::AwaitingCommit(next))
            }
            (Running, Finish(_)) => {
                a.phase = Finishing;
                Delta::observe(Observation::AwaitingCommit(next))
            }
            (Awaiting | Finishing | Rendering, Commit(_, Frame::Partial))
            | (Rendering, Commit(_, Frame::Rejected) | Fault(_)) => return Ok(self.retire(t.owner)),
            (Awaiting | Finishing, Commit(_, Frame::Rejected)) => self.recover(t, &mut a, next),
            (Awaiting, Commit(_, Frame::Accepted)) => {
                a.intent_mut().attempt = next;
                a.uploaded |= matches!(a.intent().kind, Kind::Prepare | Kind::Direct);
                if let Some(reason) = a.intent().refusal {
                    self.settle(&mut a, Outcome::Failed(reason), next)
                } else if a.intent().kind == Kind::Release {
                    self.release(a.intent().file.unwrap());
                    self.settle(&mut a, Outcome::Returned, next)
                } else {
                    if a.intent().kind.writes() {
                        let actor = self.actors.get_mut(&t.owner).unwrap();
                        let name = &a.intent().operation;
                        let port = actor
                            .binding
                            .network
                            .keys()
                            .position(|n| n == name)
                            .unwrap();
                        let count = actor.attempts.entry(name.clone()).or_default();
                        *count = count.checked_add(1).ok_or(Refusal::Exhausted)?;
                        a.intent_mut().correlation =
                            Correlation(t.owner.scope.public_namespace, port, *count);
                    }
                    a.phase = Ready;
                    Delta::observe(Observation::Ready(next))
                }
            }
            (Ready, RouteOverflow(_))
                if matches!(a.intent().kind, Kind::Direct | Kind::Prepare) =>
            {
                self.settle(&mut a, Outcome::Failed(Refusal::Budget), next)
            }
            (Ready, Reserve(_, guard)) | (Reserved, Issue(_, guard)) => {
                let acquire = a.phase == Ready && a.intent().index != 0;
                if let Err(reason) = self.authorize(t.owner, a.intent(), guard, acquire) {
                    let out = self.stop(t, &mut a, reason, false, false);
                    self.settle(&mut a, out, next)
                } else if a.phase == Ready {
                    a.intent_mut().reserved_bytes = Some(guard.request_bytes);
                    a.phase = Reserved;
                    Delta::observe(Observation::Reserved(next))
                } else {
                    Delta::command(Command::Issue(Box::new(self.issue(next, &mut a, guard))))
                }
            }
            (Issued, Reply(_, reply)) => {
                self.jobs.remove(&t);
                let advance = match reply {
                    super::Reply::Success {
                        status,
                        bytes,
                        evidence,
                    } => self.success(t, a.intent_mut(), status, bytes, evidence),
                    super::Reply::Rejected => Err(Refusal::Denied),
                    super::Reply::Lost => Err(Refusal::Unavailable),
                    super::Reply::Malformed => Err(Refusal::Protocol),
                };
                match advance {
                    Ok(true) => self.settle(&mut a, Outcome::Returned, next),
                    Ok(false) => {
                        a.phase = Ready;
                        Delta::observe(Observation::Ready(next))
                    }
                    Err(reason) => {
                        let out = self.stop(t, &mut a, reason, false, reason == Refusal::Denied);
                        self.settle(&mut a, out, next)
                    }
                }
            }
            (Ready | Reserved | Issued, Cancel(_)) => {
                let out = self.stop(t, &mut a, Refusal::Unavailable, true, false);
                self.settle(&mut a, out, next)
            }
            (Settling, Resume(_)) => {
                a.phase = Running;
                a.until = self.deadline(120);
                Delta::observe(Observation::Resumed(next, a.last.unwrap()))
            }
            (Running | Awaiting | Finishing | Ready | Reserved | Issued | Settling, Fault(_))
            | (Running | Awaiting | Finishing, Cancel(_)) => self.recover(t, &mut a, next),
            (Recovering, Recover(_)) => {
                a.phase = Rendering;
                a.until = self.deadline(120);
                Delta {
                    command: Some(Command::RenderRecovery(next)),
                    observation: Some(Observation::Recovery(next, a.last)),
                }
            }
            (Finishing | Rendering, Commit(_, Frame::Accepted)) => {
                self.actions.remove(&t);
                return Ok(Delta::observe(Observation::Finished(t)));
            }
            _ => return Ok(Delta::default()),
        };
        self.serial = serial;
        self.actions.remove(&t);
        self.actions.insert(next, a);
        Ok(d)
    }

    pub(super) fn aborted(&mut self, t: Ticket) -> Delta {
        if self
            .jobs
            .get(&t)
            .is_some_and(|j| j.state == JobState::Aborting)
        {
            self.jobs.remove(&t);
        }
        Delta::default()
    }

    pub(super) fn poll_execution(&mut self) -> Result<Option<Delta>> {
        if let Some((&t, _)) = self
            .actions
            .iter()
            .find(|(t, _)| !self.actors[&t.owner].live)
        {
            let mut a = self.actions.remove(&t).unwrap();
            let evidence = a.uncertain().or(a.last);
            return Ok(Some(a.discard(Observation::Retired(t, evidence))));
        }
        if let Some((&t, _)) = self.actions.iter().find(|(t, a)| {
            a.expired(self.clock)
                || self
                    .jobs
                    .get(t)
                    .is_some_and(|j| j.until <= self.clock.monotonic)
        }) {
            if matches!(self.actions[&t].phase, Recovering | Rendering) || self.serial == u64::MAX {
                return Ok(Some(self.retire(t.owner)));
            }
            let next = self.mint(t.owner)?;
            let mut a = self.actions.remove(&t).unwrap();
            let d = if matches!(a.phase, Ready | Reserved | Issued) {
                let cancelled = a.intent().revoked;
                let out = self.stop(t, &mut a, Refusal::Unavailable, cancelled, false);
                self.settle(&mut a, out, next)
            } else {
                self.recover(t, &mut a, next)
            };
            self.actions.insert(next, a);
            return Ok(Some(d));
        }
        if let Some((&t, j)) = self
            .jobs
            .iter_mut()
            .find(|(_, j)| j.state == JobState::Pending)
        {
            j.state = JobState::Aborting;
            j.until = self.clock.monotonic.saturating_add(30);
            return Ok(Some(Delta::command(Command::Abort(t))));
        }
        self.jobs
            .retain(|_, j| j.state != JobState::Aborting || j.until > self.clock.monotonic);
        Ok(None)
    }
}
