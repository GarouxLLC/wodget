//! Settlement of a host observation belongs to one dispatched attempt.
//! The browser supplies response metadata and optional completion facts.
//! Only the registered rule table selects the expected completion.
use super::{Attempts, Transport};
use crate::{host_table::Table, host_wire::ERR_PROTOCOL, unified::*};
use actor_broker_checked::neutral_response::{
    self, CompletionTag, ObservedCompletion, OpKind, TransportError,
};
use wodget_dom_vocab::host::*;

pub(crate) type Tables = Table<u32, RuleTable>;

pub(crate) enum Observation<'a> {
    StreamStart(&'a [u8]),
    Response(&'a [u8]),
    Completion(u8, &'a [u8]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Receipt {
    Plain,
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

fn http_refusal(status: u16) -> Option<&'static [u8]> {
    match status {
        401 => Some(b"auth_required"),
        403 => Some(b"forbidden"),
        404 => Some(b"not_found"),
        409 => Some(b"conflict"),
        400 | 405 | 412 | 413 | 415 | 422 | 429 => Some(b"denied"),
        _ => None,
    }
}

impl Attempts {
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
                    || !self.0.contains_key(&(id, attempt))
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
    let http = http_refusal(input.resp.status);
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
