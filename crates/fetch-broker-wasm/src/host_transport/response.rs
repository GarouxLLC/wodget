//! Settlement of a host observation belongs to one dispatched attempt.
//! The browser supplies response metadata and optional completion facts.
//! Only the registered rule table selects the expected completion.
use super::{Attempts, Transport};
use crate::{host_table::Table, host_wire::ERR_PROTOCOL, unified::*};
use actor_broker_checked::neutral_response::{
    self, CompletionTag, ObservedCompletion, OpKind, TransportError,
};
use wodget_dom_vocab::host::*;

pub(crate) type Tables = Table<u32, Evaluator>;

pub(crate) enum Evaluator {
    Neutral(RuleTable),
    Wire(Vec<WireRule>),
}

pub(crate) struct WireRule {
    status: u16,
    applied: bool,
    json: bool,
}

impl Evaluator {
    pub fn decode(bytes: &[u8]) -> Result<Self, i32> {
        let Some((&WIRE_TABLE, rest)) = bytes.split_first() else {
            return RuleTable::decode(bytes).map(Self::Neutral);
        };
        let mut r = crate::dom_broker::RawDecoder::new(rest);
        let count = r.read_count(MAX_WIRE_RESPONSES)?;
        let mut rules = Vec::<WireRule>::with_capacity(count);
        for _ in 0..count {
            let status = u16::try_from(r.read_u32()?).map_err(|_| ERR_PROTOCOL)?;
            let applied = r.read_bool()?;
            let json = r.read_bool()?;
            if wire_applied(status) != Some(applied) || rules.iter().any(|row| row.status == status)
            {
                return Err(ERR_PROTOCOL);
            }
            rules.push(WireRule {
                status,
                applied,
                json,
            });
        }
        r.finish()?;
        if !rules.iter().any(|row| row.applied) {
            return Err(ERR_PROTOCOL);
        }
        Ok(Self::Wire(rules))
    }
}

pub(crate) enum Observation<'a> {
    StreamStart(&'a [u8]),
    Response(&'a [u8]),
    Completion(u8, &'a [u8]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Receipt {
    Plain,
    WireStatus,
    Waiting,
    Streaming,
    Match { attempt: u32, index: u32 },
    Mismatch,
    Value,
    End,
    Failed,
}

impl Transport {
    pub(crate) fn permits_value(self) -> bool {
        match self.receipt {
            Receipt::Plain | Receipt::Value | Receipt::Streaming => true,
            // A capability may resolve locally before dispatch.
            Receipt::Waiting => self.route.driver != 0 && self.attempts == 0,
            _ => false,
        }
    }
}

impl Attempts {
    // Wire v2 decides the mutation effect at headers. Keep this attempt's
    // byte counters alive until strict UTF-8 decoding and the EOF observation.
    pub(crate) fn wire_response(
        &mut self,
        id: u32,
        net: &mut Transport,
        attempt: u32,
        rules: &[WireRule],
        seen: Observation<'_>,
        out: &mut Vec<u8>,
    ) -> Result<(), i32> {
        let key = (id, attempt);
        if attempt != 1 || !self.0.contains_key(&key) {
            return Err(ERR_PROTOCOL);
        }
        match (net.receipt, seen) {
            (Receipt::WireStatus, Observation::Response(bytes)) => {
                let status = u32::from_le_bytes(bytes.try_into().map_err(|_| ERR_PROTOCOL)?);
                let Some(index) = rules.iter().position(|r| u32::from(r.status) == status) else {
                    self.0.remove(&key);
                    net.receipt = Receipt::Failed;
                    out.push(0);
                    return Ok(());
                };
                if !rules[index].applied && !net.refused() {
                    return Err(ERR_PROTOCOL);
                }
                net.receipt = Receipt::Match {
                    attempt,
                    index: index as u32,
                };
                out.push(1);
            }
            (Receipt::Match { index, .. }, Observation::Completion(empty @ 0..=1, [])) => {
                self.0.remove(&key);
                let rule = rules.get(index as usize).ok_or(ERR_PROTOCOL)?;
                if !rule.json && empty == 0 {
                    net.receipt = Receipt::Failed;
                    out.push(0);
                } else {
                    net.receipt = Receipt::Value;
                    // One-based variant selector. Only JSON carries the original lexemes.
                    out.push((index + 1) as u8);
                    out.push(u8::from(rule.json));
                }
            }
            _ => return Err(ERR_PROTOCOL),
        }
        Ok(())
    }

    pub(crate) fn respond(
        &mut self,
        id: u32,
        net: &mut Transport,
        attempt: u32,
        table: &RuleTable,
        seen: Observation<'_>,
        out: &mut Vec<u8>,
    ) -> Result<(), i32> {
        if net.receipt == Receipt::Mismatch {
            return Err(ERR_PROTOCOL);
        }
        match seen {
            Observation::StreamStart(bytes) => {
                if !net.streaming()
                    || net.receipt != Receipt::Waiting
                    || !matches!(self.0.get(&(id, attempt)), Some(super::Input::Fresh))
                {
                    return Err(ERR_PROTOCOL);
                }
                let start = table.stream_start(bytes)?;
                net.receipt = if start.matched {
                    Receipt::Streaming
                } else {
                    Receipt::Failed
                };
                out.push(u8::from(start.matched));
                out.extend(start.match_count.to_le_bytes());
            }
            Observation::Response(bytes) => {
                if !self.0.contains_key(&(id, attempt)) {
                    return Err(ERR_PROTOCOL);
                }
                let decision = decide(table, bytes, net.route.driver, attempt)?;
                if net.streaming()
                    && !(net.receipt == Receipt::Streaming
                        || net.receipt == Receipt::Waiting && decision.next == Receipt::Failed)
                {
                    return Err(ERR_PROTOCOL);
                }
                // Consume this attempt exactly once. An applied or ambiguous
                // mutation remains unresolved for a later delivery failure.
                self.0.remove(&(id, attempt));
                if decision.refused && !net.refused() {
                    return Err(ERR_PROTOCOL);
                }
                net.receipt = decision.next;
                out.push(decision.action);
                out.push(u8::from(decision.refused));
                out.extend(decision.index.to_le_bytes());
                out.extend((decision.code.len() as u32).to_le_bytes());
                out.extend(decision.code);
            }
            Observation::Completion(tag, value) => {
                let Receipt::Match {
                    attempt: expected,
                    index,
                } = net.receipt
                else {
                    return Err(ERR_PROTOCOL);
                };
                if attempt != expected {
                    return Err(ERR_PROTOCOL);
                }
                let spec = &table
                    .rules
                    .get(index as usize)
                    .ok_or(ERR_PROTOCOL)?
                    .completion;
                let completion = ObservedCompletion {
                    present: true,
                    tag: decode_completion_tag(tag)?,
                    variant_or_code: value.to_vec(),
                };
                let valid = neutral_response::matches_completion(spec, &completion);
                net.receipt = if !valid {
                    Receipt::Mismatch
                } else if completion.tag == CompletionTag::Ok {
                    Receipt::Value
                } else {
                    Receipt::Failed
                };
                out.push(u8::from(valid));
            }
        }
        Ok(())
    }
}

struct Decision<'a> {
    action: u8,
    refused: bool,
    index: u32,
    code: &'a [u8],
    next: Receipt,
}

fn decide<'a>(
    table: &'a RuleTable,
    bytes: &[u8],
    driver: u8,
    attempt: u32,
) -> Result<Decision<'a>, i32> {
    let mut input = decode_evaluate_neutral_response(bytes)?;
    if input.transport_err != TransportError::None {
        return Err(ERR_PROTOCOL);
    }
    let http = http_refusal(input.resp.status).map(str::as_bytes);
    input.has_failure_code = http.is_some()
        || (input.completion.present
            && input.completion.tag == CompletionTag::Failed
            && !input.completion.variant_or_code.is_empty());
    let result = table.evaluate(&input)?;
    let index = result.rule_index_or_count;
    let mut decision = Decision {
        action: RESPONSE_MISMATCH,
        refused: false,
        index,
        code: &[],
        next: Receipt::Failed,
    };
    if result.eval_tag == EVAL_PROTOCOL_ERROR {
        return Ok(decision);
    }
    let rule = table.rules.get(index as usize).ok_or(ERR_PROTOCOL)?;
    let uncertain = table.kind == OpKind::Mutation && result.settled_outcome == SETTLED_UNKNOWN;
    let tag = rule.completion.tag;
    // A typed successful response with NotApplied is a definitive
    // negative result even without a failure code.
    let refused = result.verdict == VERDICT_NOT_APPLIED && (tag == CompletionTag::Ok || !uncertain);
    if uncertain && !refused {
        decision.action = RESPONSE_UNKNOWN;
        return Ok(decision);
    }
    decision.refused = refused;
    decision.action = match tag {
        CompletionTag::Ok => RESPONSE_VALUE,
        CompletionTag::Failed => {
            decision.code = if rule.completion.code.is_empty() {
                http.unwrap_or(b"unavailable")
            } else {
                &rule.completion.code
            };
            RESPONSE_FAILED
        }
        CompletionTag::End => RESPONSE_END,
    };
    decision.next = if !input.completion.present && (driver == 2 || tag == CompletionTag::Ok) {
        Receipt::Match { attempt, index }
    } else {
        match tag {
            CompletionTag::Ok => Receipt::Value,
            CompletionTag::End => Receipt::End,
            CompletionTag::Failed => Receipt::Failed,
        }
    };
    Ok(decision)
}

#[cfg(test)]
mod wire_registration {
    use super::*;

    fn table(rows: &[(u32, u8, u8)]) -> Vec<u8> {
        let mut bytes = vec![3];
        bytes.extend((rows.len() as u32).to_le_bytes());
        for &(status, applied, json) in rows {
            bytes.extend(status.to_le_bytes());
            bytes.extend([applied, json]);
        }
        bytes
    }

    #[test]
    fn wire_tables_are_closed_and_nonempty_even_with_raised_compiler_limits() {
        let mut rows: Vec<_> = (200..=299).map(|n| (n, 1, 1)).collect();
        for code in [400, 401, 403, 404, 409, 412, 413, 415, 422, 429] {
            rows.push((code, 0, 0));
        }
        assert_eq!(rows.len(), MAX_WIRE_RESPONSES);
        let bytes = table(&rows);
        assert!(matches!(Evaluator::decode(&bytes),Ok(Evaluator::Wire(rules)) if rules.len()==110));
        for n in 0..bytes.len() {
            assert!(Evaluator::decode(&bytes[..n]).is_err());
        }
        let mut trailing = bytes;
        trailing.push(0);
        assert!(Evaluator::decode(&trailing).is_err());
        assert!(Evaluator::decode(&table(&[])).is_err());
        assert!(Evaluator::decode(&table(&[(409, 0, 0)])).is_err());
        for bad in [
            (200, 1, 0),
            (201, 0, 1),
            (409, 1, 0),
            (405, 0, 0),
            (500, 0, 1),
            (65536 + 201, 1, 1),
            (201, 2, 0),
            (201, 1, 2),
        ] {
            assert!(Evaluator::decode(&table(&[(200, 1, 1), bad])).is_err());
        }
    }
}
