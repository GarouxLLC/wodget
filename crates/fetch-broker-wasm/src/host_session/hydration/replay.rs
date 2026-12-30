//! Resolve one replay observation against a pending actor intent. A successful
//! turn returns the exact actor input. No caller chooses a grant or adapter.
use super::{Binding, ERR_PROTOCOL, HostSession, Hydrating, Intent, RawDecoder};
use crate::{
    broker::{RelaySession, ReplayAccess},
    dom_broker::{MAX_WFRM_STR_BYTES, STATUS_ADMITTED},
    host_relay::Drain,
    hydration::{
        self, MAX_REPLAY_META_STR_BYTES, MAX_REPLAY_PAYLOAD_BYTES, REPLAY_HOST_OUTCOME_ERROR,
        REPLAY_HOST_OUTCOME_OK, REPLAY_KIND_ERROR, REPLAY_KIND_HISTORY, REPLAY_KIND_OK,
        REPLAY_KIND_SESSION, REPLAY_KIND_TAGGED, ReplayAdmissionContext, ReplayEntryInput,
        ReplaySource, grant_identity_key,
    },
    unified::{HOST_OP_REPLAY_HISTORY, HOST_OP_REPLAY_SESSION},
};

struct Response<'a> {
    requested: u32,
    op: &'a str,
    body: &'a str,
    kind: u8,
    label: &'a str,
    payload: &'a str,
}

impl<'a> Response<'a> {
    fn decode(bytes: &'a [u8]) -> Result<Self, i32> {
        let mut r = RawDecoder::new(bytes);
        let requested = r.read_u32()?;
        let op = r.read_str(MAX_REPLAY_META_STR_BYTES)?;
        let body = r.read_str(MAX_WFRM_STR_BYTES)?;
        let kind = match r.read_str(6)? {
            "ok" => REPLAY_KIND_OK,
            "tagged" => REPLAY_KIND_TAGGED,
            "error" => REPLAY_KIND_ERROR,
            _ => return Err(ERR_PROTOCOL),
        };
        let label = r.read_str(MAX_REPLAY_META_STR_BYTES)?;
        let payload = r.read_str(MAX_REPLAY_PAYLOAD_BYTES)?;
        r.finish()?;
        Ok(Self {
            requested,
            op,
            body,
            kind,
            label,
            payload,
        })
    }

    // An omitted ID selects the earliest exact pending call, never a watch.
    fn pending(&self, h: &Hydrating, actor: u32) -> Option<(u32, u8)> {
        let last = if self.requested == 0 {
            u32::MAX
        } else {
            self.requested
        };
        h.pending
            .range((actor, self.requested)..=(actor, last))
            .filter_map(|(&(_, id), (serial, intent))| match intent {
                Intent::Host {
                    resume: false,
                    op,
                    body,
                    op_kind,
                    ..
                } if op == self.op && body == self.body => Some((*serial, id, *op_kind)),
                _ => None,
            })
            .min()
            .map(|(_, id, kind)| (id, kind))
    }

    fn resolve(
        &self,
        ctx: &ReplayAdmissionContext<'_>,
        actor: u32,
        effect_id: u32,
        op_kind: u8,
    ) -> Option<ReplayEntryInput> {
        if let Some((&id, (class, _))) = ctx
            .host_op_ctx
            .as_ref()
            .and_then(|hosts| hosts.op_meta.iter().find(|(_, (_, name))| name == self.op))
        {
            let kind = match *class {
                HOST_OP_REPLAY_HISTORY => REPLAY_KIND_HISTORY,
                HOST_OP_REPLAY_SESSION => REPLAY_KIND_SESSION,
                _ => return None,
            };
            let outcome = match self.kind {
                REPLAY_KIND_OK if self.label.is_empty() => REPLAY_HOST_OUTCOME_OK,
                REPLAY_KIND_ERROR => REPLAY_HOST_OUTCOME_ERROR,
                _ => return None,
            };
            return Some(ReplayEntryInput::HostOpReplay {
                kind,
                outcome,
                effect_id,
                op_kind: id,
                target_id: 0,
                op_name: self.op.into(),
                error_code: self.label.into(),
                payload_or_msg: self.payload.into(),
            });
        }

        let (policy, true) = ctx.session_policy? else {
            return None;
        };
        let names = ctx.registered_grant_ops?;
        let owner = (actor as usize).checked_add(1)?;
        let mut candidates = policy.declared.iter().enumerate().filter(|(_, g)| {
            g.actor == owner
                && g.kind == op_kind
                && names
                    .get(&grant_identity_key(**g))
                    .is_some_and(|name| name == self.op)
        });
        let (declared_slot, &grant) = candidates.next()?;
        if candidates.any(|(_, other)| *other != grant) {
            return None;
        }
        let approved_slot = policy.approved.iter().position(|g| *g == grant)?;
        Some(ReplayEntryInput::QueryResponse {
            kind: self.kind,
            effect_id,
            grant,
            declared_slot,
            approved_slot,
            op_name: self.op.into(),
            variant_or_code: self.label.into(),
            payload_or_msg: self.payload.into(),
        })
    }

    fn delivery(&self, id: u32, out: &mut Vec<u8>) {
        out.push(self.kind);
        out.extend(id.to_le_bytes());
        if self.kind != REPLAY_KIND_OK {
            out.extend((self.label.len() as u32).to_le_bytes());
            out.extend(self.label.as_bytes());
        }
        out.extend((self.payload.len() as u32).to_le_bytes());
        out.extend(self.payload.as_bytes());
    }
}

// The submitted buffer is also the actor input. Check its exact framing
// and names against the agreed width and the broker's relay registry.
fn read_stores<'a>(
    bytes: &'a [u8],
    width: usize,
    registry: &Drain,
) -> Result<Vec<hydration::StoreObservation<'a>>, i32> {
    let mut r = RawDecoder::new(bytes);
    if width == 0 || (width > 1 && r.read_u32()? as usize != width) {
        return Err(ERR_PROTOCOL);
    }
    let mut rows = Vec::with_capacity(width);
    for _ in 0..width {
        let store_name = r.read_str(MAX_REPLAY_META_STR_BYTES)?;
        let store_id = registry.store_id(store_name).ok_or(ERR_PROTOCOL)?;
        rows.push(hydration::StoreObservation {
            store_name,
            store_id,
            field_name: r.read_str(MAX_REPLAY_META_STR_BYTES)?,
            relay_seq: r.read_u32()?,
            value_json: r.read_str(MAX_REPLAY_PAYLOAD_BYTES)?,
        });
    }
    r.finish()?;
    Ok(rows)
}

impl HostSession {
    pub(crate) fn admit_stores(
        &mut self,
        owner: Binding,
        turn: u64,
        bytes: &[u8],
        access: ReplayAccess<'_>,
        registry: &Drain,
        router: &RelaySession,
    ) -> Result<bool, i32> {
        self.require_hold(owner, turn).map_err(|_| ERR_PROTOCOL)?;
        let actor = owner.actor as usize;
        let Some(plan) = self.hydration.as_mut().and_then(|h| h.replay.as_mut()) else {
            return Ok(false);
        };
        if plan.actor != owner.actor || plan.admitted || !self.dom.is_actor_live(actor) {
            return Ok(false);
        }
        let Some(&width) = plan.widths.get(plan.next) else {
            return Ok(false);
        };
        let Ok(rows) = read_stores(bytes, width as usize, registry) else {
            return Ok(false);
        };
        if access
            .gate
            .admit_stores(actor, &router.live_actors, &router.approved_reads, rows)
            .is_err()
        {
            return Ok(false);
        }
        plan.admitted = true;
        Ok(true)
    }

    pub(crate) fn admit_effect(
        &mut self,
        owner: Binding,
        turn: u64,
        bytes: &[u8],
        access: ReplayAccess<'_>,
        out: &mut Vec<u8>,
    ) -> Result<bool, i32> {
        self.require_hold(owner, turn).map_err(|_| ERR_PROTOCOL)?;
        let h = self.hydration.as_mut().ok_or(ERR_PROTOCOL)?;
        let actor = owner.actor;
        let Some(plan) = h.replay.as_ref() else {
            return Ok(false);
        };
        if plan.actor != actor || plan.admitted || plan.widths.get(plan.next) != Some(&0) {
            return Ok(false);
        }
        let Ok(response) = Response::decode(bytes) else {
            return Ok(false);
        };
        let Some((id, kind)) = response.pending(h, actor) else {
            return Ok(false);
        };
        let plan = h.replay.as_mut().ok_or(ERR_PROTOCOL)?;
        let ctx = access.context(actor as usize, self.dom.is_actor_live(actor as usize));
        let Some(entry) = response.resolve(&ctx, actor, id, kind) else {
            return Ok(false);
        };
        let rc = hydration::admit_source(
            access.gate,
            actor,
            ctx,
            ReplaySource::Resolved(entry),
            |local, name, resume| {
                if local != id || name != response.op {
                    return false;
                }
                let key = (actor, id);
                if resume {
                    let Some((
                        _,
                        Intent::Host {
                            resume: watch,
                            body,
                            ..
                        },
                    )) = h.pending.get_mut(&key)
                    else {
                        return false;
                    };
                    *watch = true;
                    body.clear();
                } else {
                    h.pending.remove(&key);
                }
                true
            },
        );
        if rc != STATUS_ADMITTED {
            return Ok(false);
        }
        plan.admitted = true;
        response.delivery(id, out);
        Ok(true)
    }
}
