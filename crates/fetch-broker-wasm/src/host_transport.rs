//! Per-effect transport state. Checked grant, Open, Issue, Deliver, Return
//! and Cancel remain mandatory. This state tracks the host observations
//! that may follow those admissions and never receives credential values.
pub(crate) mod response;
use crate::host_table::Rows;
use crate::{
    dom_broker::{MAX_WFRM_STR_BYTES, RawDecoder},
    host_wire::ERR_PROTOCOL,
};
use response::Receipt;
use wodget_dom_vocab::host::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Route {
    pub slot: u32,
    pub kind: u8,
    pub driver: u8,
    limits: Limits,
}

pub(crate) fn read_routes(input: &[u8]) -> Result<Vec<(String, Route)>, i32> {
    let mut r = RawDecoder::new(input);
    let mut routes = Vec::new();
    for _ in 0..r.read_count(MAX_EFFECT_ROWS)? {
        let op = r.read_str(MAX_WFRM_STR_BYTES)?;
        let slot = r.read_u32()?;
        let kind = r.read_u8()?;
        let driver = r.read_u8()?;
        let limits = Limits {
            bytes: r.read_u32()?,
            staging: r.read_u32()?,
            slice: r.read_u32()?,
            chunks: r.read_u32()?,
            items: r.read_u32()?,
        };
        if op.is_empty() || kind > 2 || driver > DRIVER_DENIED {
            return Err(ERR_PROTOCOL);
        }
        // Effects::routes checks duplicate operations across all drivers.
        routes.push((
            op.to_owned(),
            Route {
                slot,
                kind,
                driver,
                limits,
            },
        ));
    }
    r.finish()?;
    Ok(routes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Transport {
    pub route: Route,
    pub attempts: u32,
    unresolved: u32,
    pub(super) receipt: Receipt,
}

impl Transport {
    pub fn new(route: Route) -> Self {
        Self {
            route,
            attempts: 0,
            unresolved: 0,
            receipt: Receipt::Plain,
        }
    }

    pub fn dispatched(&mut self) -> bool {
        // A trusted host capability can use several individually mediated
        // fetches. A direct request or a WASM adapter gets one dispatch.
        if self.route.driver == DRIVER_DENIED
            || self.receipt == Receipt::Mismatch
            || (self.route.driver != 2 && self.attempts != 0)
            || self.attempts == u32::MAX
        {
            return false;
        }
        if self.receipt != Receipt::Plain {
            self.receipt = Receipt::Waiting;
        }
        self.attempts += 1;
        self.unresolved += 1;
        true
    }

    pub fn refused(&mut self) -> bool {
        if self.unresolved == 0 {
            return false;
        }
        self.unresolved -= 1;
        true
    }

    pub fn unknown_completion(self) -> bool {
        // A trusted provider supplies its result after the HTTP observation.
        // The last receipt must match even when every attempt was refused.
        self.route.kind == 1
            && (self.unresolved != 0
                || self.route.driver == 2
                    && matches!(self.receipt, Receipt::Match { .. } | Receipt::Mismatch))
    }
    pub fn streaming(self) -> bool {
        self.route.kind == 2
    }
    pub fn allows_delivery(self) -> bool {
        self.route.driver != DRIVER_DENIED && (self.route.driver != 0 || self.attempts > 0)
    }
}

/// Only the temporary set of unsettled dispatches is needed. Sequence
/// numbers are monotone within a handle, including out-of-order replies.
#[derive(Default)]
pub(crate) struct Attempts(crate::host_table::Rows<(u32, u32), ()>);

impl Attempts {
    pub fn send(&mut self, handle: u32, t: &mut Transport) -> bool {
        if self.0.len() >= MAX_EFFECT_ROWS || !t.dispatched() {
            return false;
        }
        // A successful dispatch advances the attempt, so this key is fresh.
        self.0.insert((handle, t.attempts), ());
        true
    }
    pub fn refuse(&mut self, handle: u32, t: &mut Transport, attempt: u32) -> bool {
        t.receipt == Receipt::Plain && self.0.remove(&(handle, attempt)).is_some() && t.refused()
    }
    pub fn release(&mut self, handle: u32) {
        loop {
            let next = self
                .0
                .range((handle, 0)..=(handle, u32::MAX))
                .next()
                .map(|(k, _)| *k);
            let Some(key) = next else { break };
            self.0.remove(&key);
        }
    }
    pub fn retain(&mut self, live: impl Fn(u32) -> bool) {
        self.0.retain(|(handle, _), _| live(*handle));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguish_refusal_from_ambiguous_mutation() {
        let mut m = Transport::new(Route {
            slot: 2,
            kind: 1,
            driver: 0,
            limits: Limits::default(),
        });
        assert!(!m.allows_delivery() && !m.unknown_completion() && !m.refused());
        assert!(m.dispatched() && m.unknown_completion());
        assert!(!m.dispatched());
        assert!(m.refused());
        assert!(!m.unknown_completion() && !m.refused() && !m.dispatched());
        let mut cap = Transport::new(Route {
            slot: 1,
            kind: 1,
            driver: 2,
            limits: Limits::default(),
        });
        let mut attempts = Attempts::default();
        assert!(attempts.send(10, &mut cap) && attempts.send(10, &mut cap));
        assert!(attempts.refuse(10, &mut cap, 2));
        assert!(!attempts.refuse(10, &mut cap, 2) && !attempts.refuse(11, &mut cap, 1));
        assert!(cap.unknown_completion());
        assert!(attempts.refuse(10, &mut cap, 1) && !cap.unknown_completion());
        assert!(attempts.send(10, &mut cap));
        attempts.release(10);
        assert!(!attempts.refuse(10, &mut cap, 3));
        let mut s = Transport::new(Route {
            slot: 1,
            kind: 2,
            driver: 0,
            limits: Limits::default(),
        });
        assert!(s.dispatched() && s.streaming() && !s.unknown_completion());
    }
}

/// A reader belongs to one live transport. Only the unfinished line survives
/// a call. Completed values must be copied before the next broker call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Limits {
    bytes: u32,
    staging: u32,
    slice: u32,
    chunks: u32,
    items: u32,
}
#[derive(Default)]
pub(crate) struct Readers {
    live: Rows<u32, Body>,
    held: usize,
}

#[derive(Debug, Default)]
struct Body {
    pending: Vec<u8>,
    bytes: u32,
    chunks: u32,
    items: u32,
    eof: bool,
    failed: bool,
    grants: u32,
    tail: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Stop {
    Bytes = 1,
    Staging,
    Chunks,
    Items,
    Encoding,
    State,
}

fn cap(n: u32) -> u32 {
    if n == 0 { u32::MAX } else { n }
}

impl Body {
    fn line(&mut self, limits: Limits, out: &mut Vec<u8>) -> Result<(), Stop> {
        let value = std::str::from_utf8(&self.pending)
            .map_err(|_| Stop::Encoding)?
            .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
        if !value.is_empty() {
            if self.items == cap(limits.items) {
                return Err(Stop::Items);
            }
            self.items += 1;
            self.grants += 1;
            out.extend((value.len() as u32).to_le_bytes());
            out.extend(value.as_bytes());
        }
        self.pending.clear();
        self.tail = 0;
        Ok(())
    }

    fn read(
        &mut self,
        limits: Limits,
        ndjson: bool,
        eof: bool,
        bytes: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), Stop> {
        if self.eof || self.grants != 0 || (eof && !bytes.is_empty()) {
            return Err(Stop::State);
        }
        if eof {
            self.eof = true;
            if ndjson {
                self.line(limits, out)?;
            }
            return Ok(());
        }
        if bytes.len() > cap(limits.staging) as usize {
            return Err(Stop::Staging);
        }
        self.bytes = self
            .bytes
            .checked_add(bytes.len() as u32)
            .filter(|n| *n <= cap(limits.bytes))
            .ok_or(Stop::Bytes)?;
        if bytes.is_empty() {
            self.chunks = self
                .chunks
                .checked_add(1)
                .filter(|n| *n <= cap(limits.chunks))
                .ok_or(Stop::Chunks)?;
        }
        for slice in bytes.chunks(cap(limits.slice) as usize) {
            if self.chunks == cap(limits.chunks) {
                return Err(Stop::Chunks);
            }
            self.chunks += 1;
            if !ndjson {
                continue;
            }
            // Check only the incomplete UTF-8 suffix and this slice. Preserve
            // TextDecoder fatal behavior before exposing lines in this slice.
            let start = self.pending.len() - self.tail;
            let old = self.pending.len();
            self.pending.extend_from_slice(slice);
            let tail = match std::str::from_utf8(&self.pending[start..]) {
                Ok(_) => 0,
                Err(e) if e.error_len().is_none() => self.pending.len() - start - e.valid_up_to(),
                Err(_) => return Err(Stop::Encoding),
            };
            self.pending.truncate(old);
            for part in slice.split_inclusive(|b| *b == b'\n') {
                if self.pending.len() + part.len() > MAX_WFRM_STR_BYTES {
                    return Err(Stop::Bytes);
                }
                self.pending.extend_from_slice(part);
                if part.ends_with(b"\n") {
                    self.line(limits, out)?;
                }
            }
            self.tail = tail;
        }
        Ok(())
    }
}

impl Readers {
    pub(crate) fn remove(&mut self, id: u32) {
        if let Some(body) = self.live.remove(&id) {
            self.held -= body.pending.capacity();
        }
    }
    pub(crate) fn retain(&mut self, live: impl Fn(u32) -> bool) {
        self.live.retain(|id, body| {
            if live(*id) {
                true
            } else {
                self.held -= body.pending.capacity();
                false
            }
        });
    }
    pub(crate) fn grant(&mut self, id: u32, end: bool) -> bool {
        let Some(body) = self.live.get_mut(&id) else {
            return false;
        };
        if end {
            return body.eof && !body.failed && body.grants == 0;
        }
        if body.grants == 0 {
            return false;
        }
        body.grants -= 1;
        true
    }
    pub(crate) fn observe(
        &mut self,
        id: u32,
        route: Route,
        phase: u8,
        bytes: &[u8],
        out: &mut Vec<u8>,
    ) {
        let at = out.len();
        out.extend([0; 5]);
        let body = self.live.or_default(id);
        self.held -= body.pending.capacity();
        let result = if self.held + body.pending.len() + bytes.len() > MAX_DRAIN_BYTES {
            Err(Stop::Bytes)
        } else {
            body.read(route.limits, route.kind == 2, phase == 1, bytes, out)
        };
        self.held += body.pending.capacity();
        if let Err(reason) = result {
            out[at] = reason as u8;
            body.failed = true;
            body.eof = true;
        }
        out[at + 1..at + 5].copy_from_slice(&body.grants.to_le_bytes());
    }
}

#[cfg(test)]
mod body_tests {
    use super::*;
    #[test]
    fn split_utf8_credits_and_eof() {
        let route = Route {
            slot: 3,
            driver: 0,
            kind: 2,
            limits: Limits {
                slice: 2,
                staging: 8,
                bytes: 10,
                chunks: 6,
                items: 2,
            },
        };
        let mut t = Readers::default();
        let mut out = Vec::new();
        t.observe(1, route, 0, b"\"\xf0\x9f", &mut out);
        assert_eq!(out, [0; 5]);
        out.clear();
        t.observe(1, route, 0, b"\x8c\xb1\"\n 4", &mut out);
        assert_eq!(&out[9..], "\"🌱\"".as_bytes());
        assert!(!t.grant(1, true) && t.grant(1, false) && !t.grant(1, false));
        out.clear();
        t.observe(1, route, 1, &[], &mut out);
        assert_eq!(&out[9..], b"4");
        assert!(t.grant(1, false) && t.grant(1, true));
        t.remove(1);
        assert!(t.live.is_empty() && t.held == 0 && !t.grant(1, true));
    }
    #[test]
    fn budgets_and_incomplete_tail() {
        let limits = Limits {
            bytes: 5,
            staging: 4,
            slice: 2,
            chunks: 2,
            items: 1,
        };
        for (first, next, eof, reason) in [
            (&b"12"[..], &b"3456"[..], false, Stop::Bytes),
            (b"", b"12345", false, Stop::Staging),
            (b"123", b"", false, Stop::Chunks),
            (b"1\n", b"2\n", false, Stop::Items),
            (b"\xf0", b"", true, Stop::Encoding),
            (b"\xf0", b"x", false, Stop::Encoding),
        ] {
            let mut b = Body::default();
            b.read(limits, true, false, first, &mut vec![]).unwrap();
            b.grants = 0;
            assert_eq!(b.read(limits, true, eof, next, &mut vec![]), Err(reason));
        }
        let mut query = Body::default();
        query
            .read(limits, false, false, b"1\n2\n", &mut vec![])
            .unwrap();
        assert_eq!(query.grants, 0);
    }
}
