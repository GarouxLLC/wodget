//! Private local text effects. The browser owns Files and object URLs.
//! All author expressions, admission, decoding and outcomes stay in Rust.
use super::*;
use serde_json::{Value as Json, json};

pub fn decode(raw: &[u8], expected: u32) -> Option<&str> {
    if expected == 0 || expected > 65536 || raw.len() != expected as usize {
        return None;
    }
    let bytes = raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw);
    std::str::from_utf8(bytes).ok()
}

#[derive(Default)]
pub(crate) struct Exports {
    pending: Option<(u64, Ticket)>,
    urls: Vec<(u64, Ticket)>,
}
impl Exports {
    pub fn begin(
        &mut self,
        rt: &mut Session,
        now: Clock,
        gesture: Gesture,
    ) -> Result<(Turn, Option<Json>)> {
        if !rt.adopted()
            || rt.executing
            || rt.picker.is_some()
            || rt.pending.is_some()
            || self.pending.is_some()
            || !rt.program.transport.as_ref().is_some_and(|p| p.local)
        {
            return Err(Error::Busy);
        }
        let (basename, text) = rt.program.export(&rt.state)?;
        let operation = rt
            .program
            .save
            .as_ref()
            .ok_or(Error::Stale)?
            .operation
            .clone();
        let serial = gesture.serial;
        let result = rt.apply(
            now,
            Event::Save {
                operation: &operation,
                gesture,
                basename: &basename,
                text: &text,
            },
        );
        match result {
            Ok(Delta {
                command: Some(Command::Save(ticket)),
                ..
            }) => {
                self.pending = Some((serial, ticket));
                self.urls.push((serial, ticket));
                Ok((
                    Turn::plain(Delta::default()),
                    Some(json!({"serial":serial,"name":basename,"text":text})),
                ))
            }
            Err(Error::Refused(reason @ (Refusal::Budget | Refusal::Denied | Refusal::Busy))) => {
                if reason == Refusal::Denied && !transfer_core::save_name(&basename)
                    || reason != Refusal::Denied
                {
                    return Ok((notice(rt, now, Some(reason))?, None));
                }
                Err(Error::Refused(reason))
            }
            Err(e) => Err(e),
            _ => Err(Error::Stale),
        }
    }
    pub fn finish(
        &mut self,
        rt: &mut Session,
        now: Clock,
        serial: u64,
        requested: bool,
    ) -> Result<Turn> {
        let (_, ticket) = self
            .pending
            .filter(|(id, _)| *id == serial)
            .ok_or(Error::Stale)?;
        let delta = rt.apply(now, Event::SaveIssued(ticket, requested))?;
        if !matches!(delta.observation,Some(Observation::SaveResult(t,ok)) if t==ticket && ok==requested)
        {
            return Err(Error::Stale);
        }
        self.pending = None;
        if !requested {
            self.revoke(ticket)?;
        }
        notice(rt, now, (!requested).then_some(Refusal::Unavailable))
    }
    pub fn revoke(&mut self, ticket: Ticket) -> Result<u64> {
        let index = self
            .urls
            .iter()
            .position(|(_, t)| *t == ticket)
            .ok_or(Error::Stale)?;
        if self.pending.is_some_and(|(_, t)| t == ticket) {
            self.pending = None;
        }
        Ok(self.urls.swap_remove(index).0)
    }
}
fn notice(rt: &mut Session, now: Clock, failure: Option<Refusal>) -> Result<Turn> {
    // The physical request cannot be rolled back by the view transaction.
    let settled = Some(failure.map_or(Outcome::Returned, Outcome::Failed));
    let mut turn = match render_notice(rt, now, failure) {
        Ok(batch) => Turn {
            batch: Some(batch),
            ..Turn::plain(Delta::default())
        },
        Err(_) => Turn::plain(rt.retire(now)?),
    };
    turn.settled = settled;
    Ok(turn)
}
fn render_notice(rt: &mut Session, now: Clock, failure: Option<Refusal>) -> Result<Batch> {
    let button = rt.program.save.as_ref().ok_or(Error::Stale)?;
    let outcome = match failure {
        None => Value::Tagged(
            "Returned",
            Box::new(Value::Record(State::from([(
                "requested".into(),
                Value::Bool(true),
            )]))),
        ),
        Some(reason) => Value::Tagged("Failed", Box::new(Value::problem(reason))),
    };
    let mut state = rt.state.clone();
    let env = State::from([(button.parameter.clone(), outcome)]);
    if rt
        .program
        .start(&mut state, &button.handler, env, None)?
        .is_some()
    {
        return Err(Error::Render);
    }
    rt.prepare(Pending::Notice, state, now)
}
#[test]
fn strict_file_bytes() {
    assert_eq!(
        decode(b"\xef\xbb\xbf\xef\xbb\xbf\r\n", 8),
        Some("\u{feff}\r\n")
    );
    assert_eq!(decode(b"\xc3", 1), None);
    assert_eq!(decode(b"a", 2), None);
    assert_eq!(decode(b"bad", 2), None);
    assert_eq!(decode(&vec![b'a'; 65536], 65536).unwrap().len(), 65536);
    assert_eq!(decode(&vec![b'a'; 65537], 65537), None);
}
