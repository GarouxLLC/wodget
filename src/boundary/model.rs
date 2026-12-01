//! Pure operation state shared by PN and the prospective boundary profile.
//! Host observations are trusted model inputs, not actor-provided evidence.
use crate::execution::outcome::{self, Disposition};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub mount: u64,
    pub actor: String,
    pub generation: u64,
    pub session_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub scope: Scope,
    pub capability: String,
    pub binding: String,
    pub sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    Denied,
    Forbidden,
    NotFound,
    Conflict,
    SessionExpired,
    AuthRequired,
    Protocol,
    Budget,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Retry {
    Never,
    Safe,
    Explicit,
}
impl FailureCode {
    pub const ALL: &'static [Self] = &[
        Self::Denied,
        Self::Forbidden,
        Self::NotFound,
        Self::Conflict,
        Self::SessionExpired,
        Self::AuthRequired,
        Self::Protocol,
        Self::Budget,
        Self::Unavailable,
    ];
    pub const fn retry(self) -> Retry {
        match self {
            Self::AuthRequired => Retry::Explicit,
            Self::NotFound | Self::Conflict | Self::Unavailable => Retry::Safe,
            _ => Retry::Never,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Query,
    Mutation,
    Stream,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    ObservedTransport,
    OpaqueTrusted,
    Pure,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Request,
    Result,
    Error,
    Item,
    Terminal,
    Cleanup,
}

/// An independently supplied model grant, constructed by trusted orchestration.
/// Creating this Rust record is not public language/policy approval.
#[derive(Clone, Debug)]
pub struct Grant {
    pub scope: Scope,
    pub capability: String,
    pub binding: String,
    pub kind: Kind,
    pub dispatch: Dispatch,
    pub ports: Vec<Port>,
    pub item_limit: u64,
    pub allow_late_receipt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Applied,
    NotApplied,
    Indeterminate,
}
/// Not deserializable. Only host-side observation/validation produces this input.
#[derive(Clone, Debug)]
pub struct HostReceipt {
    pub invocation: Invocation,
    pub verdict: Verdict,
    /// Host evaluator's independent receipt/result consistency check. This is
    /// never read from an adapter offer or Failure payload.
    pub consistent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    Returned,
    Ended,
    Failed(FailureCode, Retry),
    Cancelled,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelError {
    Identity,
    Grant,
    Phase,
    Budget,
    Receipt,
}

#[derive(Clone, Debug)]
pub struct Operation {
    grant: Grant,
    invocation: Invocation,
    entered: bool,
    instance: bool,
    disposed: bool,
    dispatched: bool,
    receipt: Option<Verdict>,
    pending: Option<u64>,
    delivered: u64,
    terminal: Option<Terminal>,
    terminal_delivered: bool,
    retired: bool,
    cleaned: bool,
}
impl Operation {
    pub fn open(grant: Grant, invocation: Invocation) -> Result<Self, ModelError> {
        if grant.scope != invocation.scope
            || grant.capability != invocation.capability
            || grant.binding != invocation.binding
        {
            return Err(ModelError::Identity);
        }
        if grant.scope.actor.is_empty()
            || grant.scope.actor.len() > crate::limits::authority_actor_bytes()
            || grant.capability.is_empty()
            || grant.binding.is_empty()
            || grant.item_limit == 0
        {
            return Err(ModelError::Grant);
        }
        let required: &[Port] = if grant.kind == Kind::Stream {
            &[
                Port::Request,
                Port::Item,
                Port::Error,
                Port::Terminal,
                Port::Cleanup,
            ]
        } else {
            &[Port::Request, Port::Result, Port::Error, Port::Cleanup]
        };
        if required.iter().any(|p| !grant.ports.contains(p)) {
            return Err(ModelError::Grant);
        }
        Ok(Self {
            grant,
            invocation,
            entered: false,
            instance: false,
            disposed: false,
            dispatched: false,
            receipt: None,
            pending: None,
            delivered: 0,
            terminal: None,
            terminal_delivered: false,
            retired: false,
            cleaned: false,
        })
    }
    fn identity(&self, invocation: &Invocation) -> Result<(), ModelError> {
        if invocation != &self.invocation {
            Err(ModelError::Identity)
        } else {
            Ok(())
        }
    }
    fn live(&self, invocation: &Invocation) -> Result<(), ModelError> {
        self.identity(invocation)?;
        if self.retired || self.terminal.is_some() {
            Err(ModelError::Phase)
        } else {
            Ok(())
        }
    }
    /// Host records successful ABI instance validation. No factory effects are allowed.
    pub fn install_instance(&mut self, invocation: &Invocation) -> Result<(), ModelError> {
        self.live(invocation)?;
        if self.instance || self.entered {
            return Err(ModelError::Phase);
        }
        self.instance = true;
        Ok(())
    }
    pub fn enter(&mut self, invocation: &Invocation) -> Result<(), ModelError> {
        self.live(invocation)?;
        if self.entered || !self.instance {
            return Err(ModelError::Phase);
        }
        self.entered = true;
        if self.grant.dispatch == Dispatch::OpaqueTrusted && self.grant.kind == Kind::Mutation {
            self.dispatched = true;
        }
        Ok(())
    }
    pub fn issue(&mut self, invocation: &Invocation) -> Result<(), ModelError> {
        self.live(invocation)?;
        if !self.entered || self.dispatched || self.grant.dispatch != Dispatch::ObservedTransport {
            return Err(ModelError::Phase);
        }
        self.dispatched = true;
        Ok(())
    }
    pub fn observe_receipt(&mut self, receipt: HostReceipt) -> Result<(), ModelError> {
        self.identity(&receipt.invocation)?;
        if !self.dispatched
            || self.grant.dispatch != Dispatch::ObservedTransport
            || self.receipt.is_some()
            || ((self.retired || self.terminal.is_some()) && !self.grant.allow_late_receipt)
        {
            return Err(ModelError::Phase);
        }
        if !receipt.consistent {
            if self.terminal.is_none() && !self.retired {
                self.finish_failure(FailureCode::Protocol, false);
            }
            return Err(ModelError::Receipt);
        }
        self.receipt = Some(receipt.verdict);
        // A late observation never changes an already published terminal outcome.
        Ok(())
    }
    pub fn stage_item(&mut self, invocation: &Invocation) -> Result<u64, ModelError> {
        self.live(invocation)?;
        if !self.entered || self.grant.kind != Kind::Stream {
            return Err(ModelError::Phase);
        }
        if self.pending.is_some() {
            self.finish_failure(FailureCode::Protocol, false);
            return Err(ModelError::Phase);
        }
        if self.delivered >= self.grant.item_limit {
            self.finish_failure(FailureCode::Budget, false);
            return Err(ModelError::Budget);
        }
        let sequence = self.delivered + 1;
        self.pending = Some(sequence);
        Ok(sequence)
    }
    /// Called at committed actor-state delivery, never at mere queue acceptance.
    pub fn commit_item(
        &mut self,
        invocation: &Invocation,
        sequence: u64,
    ) -> Result<(), ModelError> {
        self.live(invocation)?;
        if self.pending != Some(sequence) {
            return Err(ModelError::Phase);
        }
        self.pending = None;
        self.delivered = sequence;
        Ok(())
    }
    pub fn complete(&mut self, invocation: &Invocation) -> Result<Terminal, ModelError> {
        self.live(invocation)?;
        if !self.entered {
            return Err(ModelError::Phase);
        }
        if self.pending.is_some() {
            return Ok(self.finish_failure(FailureCode::Protocol, false));
        }
        if self.grant.dispatch == Dispatch::ObservedTransport
            && self.dispatched
            && self.receipt.is_none()
        {
            return Ok(self.finish_failure(FailureCode::Protocol, false));
        }
        let terminal = if self.grant.kind == Kind::Stream {
            Terminal::Ended
        } else {
            Terminal::Returned
        };
        self.terminal = Some(terminal);
        Ok(terminal)
    }
    pub fn fail(
        &mut self,
        invocation: &Invocation,
        code: FailureCode,
    ) -> Result<Terminal, ModelError> {
        self.live(invocation)?;
        let code = if self.pending.is_some() {
            FailureCode::Protocol
        } else {
            code
        };
        Ok(self.finish_failure(code, false))
    }
    pub fn cancel(&mut self, invocation: &Invocation) -> Result<Terminal, ModelError> {
        self.identity(invocation)?;
        if self.retired || self.terminal_delivered {
            return Err(ModelError::Phase);
        }
        if let Some(terminal) = self.terminal {
            // Settlement may race cancellation before actor publication. Keep
            // the settled classification for host diagnostics, but revoke its
            // delivery entitlement. An already delivered result is immutable.
            self.retired = true;
            return Ok(terminal);
        }
        Ok(self.finish_failure(FailureCode::Unavailable, true))
    }
    fn finish_failure(&mut self, code: FailureCode, cancelled: bool) -> Terminal {
        self.pending = None;
        let terminal = match outcome::classify(
            self.grant.kind == Kind::Mutation,
            self.dispatched,
            self.receipt == Some(Verdict::NotApplied),
            cancelled,
        ) {
            Disposition::Unknown => Terminal::Unknown,
            Disposition::Cancelled => Terminal::Cancelled,
            Disposition::Failed => Terminal::Failed(code, code.retry()),
        };
        self.terminal = Some(terminal);
        terminal
    }
    pub fn retire(&mut self, invocation: &Invocation) -> Result<(), ModelError> {
        self.identity(invocation)?;
        if self.terminal.is_none() {
            self.finish_failure(FailureCode::SessionExpired, true);
        }
        self.retired = true;
        Ok(())
    }
    /// Exactly one cleanup entitlement; caller owns actual release/timeout IO.
    pub fn take_cleanup(&mut self) -> bool {
        if self.cleaned || (self.terminal.is_none() && !self.retired) {
            return false;
        }
        self.cleaned = true;
        true
    }
    /// An invalid/failed factory never supplies a disposer. Host fallback cleanup
    /// is separate and remains required even if this disposer throws or hangs.
    pub fn take_dispose(&mut self) -> bool {
        if !self.instance || self.disposed || self.terminal.is_none() {
            return false;
        }
        self.disposed = true;
        true
    }
    pub fn terminal(&self) -> Option<Terminal> {
        self.terminal
    }
    pub fn delivered(&self) -> u64 {
        self.delivered
    }
    pub fn pending(&self) -> Option<u64> {
        self.pending
    }
    pub fn can_deliver_terminal(&self) -> bool {
        !self.retired && !self.terminal_delivered && self.terminal.is_some()
    }
    /// One accepted terminal publication to the live owner, separate from
    /// settling/classifying the invocation and from resource disposal.
    pub fn deliver_terminal(&mut self, invocation: &Invocation) -> Result<Terminal, ModelError> {
        self.identity(invocation)?;
        if !self.can_deliver_terminal() {
            return Err(ModelError::Phase);
        }
        self.terminal_delivered = true;
        Ok(self.terminal.expect("delivery checked terminal"))
    }
}
