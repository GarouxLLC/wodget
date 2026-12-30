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
    // Set while a single-result decoder is pending, or permanently on a buffer error.
    buffer_blocked: bool,
    pub(super) receipt: Receipt,
}

impl Transport {
    pub fn new(route: Route) -> Self {
        Self {
            route,
            attempts: 0,
            unresolved: 0,
            buffer_blocked: false,
            receipt: Receipt::Plain,
        }
    }

    pub fn dispatched(&mut self) -> bool {
        // A trusted host capability can use several individually mediated
        // fetches. A direct request or a WASM adapter gets one dispatch.
        if self.route.driver == DRIVER_DENIED
            || self.buffer_blocked
            || self.receipt == Receipt::Mismatch
            || (self.route.driver != 2 && self.attempts != 0)
            || self.attempts == u32::MAX
        {
            return false;
        }
        if !matches!(self.receipt, Receipt::Plain | Receipt::WireStatus) {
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
        !self.buffer_blocked
            && self.route.driver != DRIVER_DENIED
            && (self.route.driver != 0 || self.attempts > 0)
    }
}

/// The browser retains buffered bytes. A trusted driver can read several
/// responses concurrently, so each dispatch owns its own packet counters.
#[derive(Default)]
enum Input {
    #[default]
    Fresh,
    Live,
    Buffered {
        allowance: u32,
        bytes: u32,
        chunks: u32,
    },
    Decoding {
        remaining: u32,
        items: u32,
    },
    Decoded,
}

impl Input {
    fn packet(&mut self, limits: Limits, allowance: u32, len: u32) -> Result<u32, Stop> {
        let (bytes, chunks) = match *self {
            Self::Fresh => (0, 0),
            Self::Buffered {
                allowance: bound,
                bytes,
                chunks,
            } if bound == allowance => (bytes, chunks),
            _ => return Err(Stop::State),
        };
        let bytes = bytes
            .checked_add(len)
            .filter(|&n| n <= allowance && n <= cap(limits.bytes))
            .ok_or(Stop::Bytes)?;
        if len > cap(limits.staging) {
            return Err(Stop::Staging);
        }
        // An empty native read charges a chunk. Unlike a live stream,
        // no item can escape before every slice has been admitted.
        let slices = len.max(1).div_ceil(cap(limits.slice));
        let chunks = chunks
            .checked_add(slices)
            .filter(|&n| n <= cap(limits.chunks))
            .ok_or(Stop::Chunks)?;
        *self = Self::Buffered {
            allowance,
            bytes,
            chunks,
        };
        Ok(bytes)
    }
}

/// Sequence numbers are monotone within a handle, including out-of-order replies.
#[derive(Default)]
pub(crate) struct Attempts(Rows<(u32, u32), Input>);

impl Attempts {
    pub fn send(&mut self, handle: u32, t: &mut Transport) -> bool {
        if self.0.len() >= MAX_EFFECT_ROWS || !t.dispatched() {
            return false;
        }
        // A successful dispatch advances the attempt, so this key is fresh.
        self.0.insert((handle, t.attempts), Input::Fresh);
        true
    }
    pub fn refuse(&mut self, handle: u32, t: &mut Transport, attempt: u32) -> bool {
        let key = (handle, attempt);
        if t.receipt != Receipt::Plain || !self.0.contains_key(&key) || !t.refused() {
            return false;
        }
        // A direct wire response can establish NotApplied at headers.
        // Its sole reader remains bound until the terminal host event.
        if t.route.driver != 0 {
            self.0.remove(&key);
        }
        true
    }

    pub fn live_reader(&mut self, handle: u32) -> bool {
        match self.0.get_mut(&(handle, 1)) {
            Some(input @ (Input::Fresh | Input::Live)) => {
                *input = Input::Live;
                true
            }
            _ => false,
        }
    }

    /// The confined adapter gets one dispatch. Browser EOF joins already
    /// charged packets. Slicing the joined input does not charge them again.
    pub fn decode_single(
        &mut self,
        handle: u32,
        net: &mut Transport,
        phase: u8,
        data: &[u8],
        out: &mut Vec<u8>,
    ) -> bool {
        let key = (handle, 1);
        let Some(input) = self.0.get_mut(&key) else {
            return false;
        };
        let limits = net.route.limits;
        let mut stop = 0;
        let mut value = 0;
        if phase == CAP_PACKET {
            let total = match input {
                Input::Fresh => 0,
                Input::Buffered { bytes, .. } => *bytes,
                _ => return false,
            };
            if data != total.to_le_bytes() {
                return false;
            }
            net.buffer_blocked = true;
            *input = Input::Decoding {
                remaining: total,
                items: 0,
            };
        } else if !data.is_empty() {
            return false;
        }
        let Input::Decoding { remaining, items } = input else {
            return false;
        };
        match phase {
            CAP_PACKET | CAP_NEXT if phase == CAP_PACKET || *remaining != 0 => {
                value = (*remaining).min(cap(limits.slice));
                *remaining -= value;
            }
            CAP_ITEM => match Body::charge(items, limits.items, Stop::Items) {
                Ok(()) => value = *items,
                Err(reason) => stop = reason as u8,
            },
            CAP_END if *remaining != 0 => stop = CAP_UNREAD,
            CAP_END if *items != 1 => {
                stop = CAP_CARDINALITY;
                value = *items;
            }
            CAP_END => {
                *input = Input::Decoded;
                net.buffer_blocked = false;
            }
            _ => return false,
        }
        if stop != 0 {
            self.0.remove(&key);
        }
        out.push(stop);
        out.extend(value.to_le_bytes());
        true
    }

    pub fn buffered(
        &mut self,
        handle: u32,
        net: &mut Transport,
        data: &[u8],
        out: &mut Vec<u8>,
    ) -> bool {
        if net.receipt == Receipt::WireStatus {
            return false;
        }
        let ([serial, allowance, len], []) = data.as_chunks::<4>() else {
            return false;
        };
        let key = (handle, u32::from_le_bytes(*serial));
        let Some(input) = self.0.get_mut(&key) else {
            return false;
        };
        let (stop, total) = match input.packet(
            net.route.limits,
            u32::from_le_bytes(*allowance),
            u32::from_le_bytes(*len),
        ) {
            Ok(n) => (0, n),
            Err(Stop::State) => return false,
            Err(reason) => {
                self.0.remove(&key);
                net.buffer_blocked = true;
                (reason as u8, 0)
            }
        };
        out.push(stop);
        out.extend(total.to_le_bytes());
        true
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
    fn single_result_holds_delivery_until_one_item_and_decoder_end() {
        for count in 0..=2 {
            let mut t = Transport::new(Route {
                slot: 3,
                kind: 0,
                driver: 1,
                limits: Limits::default(),
            });
            let mut a = Attempts::default();
            let mut out = Vec::new();
            assert!(a.send(1, &mut t));
            assert!(a.decode_single(1, &mut t, CAP_PACKET, &[0; 4], &mut out));
            assert!(!t.allows_delivery());
            for _ in 0..count {
                assert!(a.decode_single(1, &mut t, CAP_ITEM, &[], &mut out));
                assert!(!t.allows_delivery());
            }
            assert!(a.decode_single(1, &mut t, CAP_END, &[], &mut out));
            assert_eq!(t.allows_delivery(), count == 1);
            assert!(!a.decode_single(1, &mut t, CAP_END, &[], &mut out));
            a.release(1);
            assert!(a.0.is_empty());
        }
    }

    #[test]
    fn direct_wire_refusal_preserves_only_the_inflight_body() {
        let mut t = Transport::new(Route {
            slot: 1,
            kind: 1,
            driver: 0,
            limits: Limits::default(),
        });
        let mut a = Attempts::default();
        let mut out = Vec::new();
        let bytes = [1, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0];
        assert!(a.send(1, &mut t));
        assert!(a.refuse(1, &mut t, 1));
        assert!(!a.refuse(1, &mut t, 1));
        assert!(a.buffered(1, &mut t, &bytes, &mut out));
        assert_eq!(out, [0, 2, 0, 0, 0]);
        assert!(!a.live_reader(1));
        out.clear();
        assert!(a.buffered(1, &mut t, &bytes, &mut out));
        assert_eq!(out, [1, 0, 0, 0, 0]);
        assert!(!t.unknown_completion() && !t.allows_delivery());
        assert!(!a.buffered(1, &mut t, &bytes, &mut out));
    }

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
    remaining: u32,
    input_closed: bool,
    decoder_done: bool,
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
    Unread = CAP_UNREAD,
}

fn cap(n: u32) -> u32 {
    if n == 0 { u32::MAX } else { n }
}

impl Body {
    fn packet(&mut self, limits: Limits, len: u32) -> Result<(), Stop> {
        if len > cap(limits.staging) {
            return Err(Stop::Staging);
        }
        self.bytes = self
            .bytes
            .checked_add(len)
            .filter(|n| *n <= cap(limits.bytes))
            .ok_or(Stop::Bytes)?;
        Ok(())
    }

    fn charge(used: &mut u32, bound: u32, reason: Stop) -> Result<(), Stop> {
        if *used == cap(bound) {
            return Err(reason);
        }
        *used += 1;
        Ok(())
    }

    // A capability owns its parser. The host reports lengths and results,
    // never the contents of a packet. Charge one slice at a time so a
    // later limit failure preserves earlier synchronous deliveries.
    fn confined(&mut self, limits: Limits, phase: u8, data: &[u8]) -> Result<u32, Stop> {
        if self.eof || self.grants != 0 {
            return Err(Stop::State);
        }
        match phase {
            CAP_PACKET if !self.input_closed && self.remaining == 0 => {
                let size = u32::from_le_bytes(data.try_into().map_err(|_| Stop::State)?);
                if size != 0 && self.decoder_done {
                    return Err(Stop::Unread);
                }
                self.packet(limits, size)?;
                self.remaining = size;
            }
            _ if !data.is_empty() => return Err(Stop::State),
            CAP_NEXT if self.remaining != 0 => {}
            CAP_EOF if !self.input_closed && self.remaining == 0 => {
                self.input_closed = true;
                self.eof = self.decoder_done;
                return Ok(0);
            }
            CAP_ITEM | CAP_END if !self.decoder_done && (self.bytes != 0 || self.input_closed) => {
                if phase == CAP_ITEM {
                    Self::charge(&mut self.items, limits.items, Stop::Items)?;
                    self.grants = 1;
                } else if self.remaining == 0 {
                    self.decoder_done = true;
                    self.eof = self.input_closed;
                } else {
                    return Err(Stop::Unread);
                }
                return Ok(0);
            }
            _ => return Err(Stop::State),
        }
        Self::charge(&mut self.chunks, limits.chunks, Stop::Chunks)?;
        let size = self.remaining.min(cap(limits.slice));
        self.remaining -= size;
        Ok(size)
    }

    fn line(&mut self, limits: Limits, out: &mut Vec<u8>) -> Result<(), Stop> {
        let value = std::str::from_utf8(&self.pending)
            .map_err(|_| Stop::Encoding)?
            .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
        if !value.is_empty() {
            Self::charge(&mut self.items, limits.items, Stop::Items)?;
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
        self.packet(limits, bytes.len() as u32)?;
        if bytes.is_empty() {
            Self::charge(&mut self.chunks, limits.chunks, Stop::Chunks)?;
        }
        for slice in bytes.chunks(cap(limits.slice) as usize) {
            Self::charge(&mut self.chunks, limits.chunks, Stop::Chunks)?;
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
        let result = if route.driver == 1 {
            body.confined(route.limits, phase, bytes)
        } else if self.held + body.pending.len() + bytes.len() > MAX_DRAIN_BYTES {
            Err(Stop::Bytes)
        } else {
            body.read(route.limits, route.kind == 2, phase == 1, bytes, out)
                .map(|()| body.grants)
        };
        self.held += body.pending.capacity();
        let count = result.unwrap_or_else(|reason| {
            out[at] = reason as u8;
            body.failed = true;
            body.eof = true;
            // Only direct decoding can yield lines before a later
            // failure in this packet. Never grant a failed cap item.
            if route.driver == 1 {
                body.grants = 0;
            }
            body.grants
        });
        out[at + 1..at + 5].copy_from_slice(&count.to_le_bytes());
    }
}

#[cfg(test)]
mod body_tests {
    use super::*;

    fn confined(reader: &mut Readers, phase: u8, data: &[u8]) -> (u8, u32) {
        let route = Route {
            slot: 1,
            driver: 1,
            kind: 2,
            limits: Limits {
                bytes: 5,
                staging: 4,
                slice: 2,
                chunks: 2,
                items: 1,
            },
        };
        let mut out = Vec::new();
        reader.observe(1, route, phase, data, &mut out);
        (out[0], u32::from_le_bytes(out[1..].try_into().unwrap()))
    }

    #[test]
    fn confined_needs_one_grant_per_item_and_both_ends() {
        for ends in [[CAP_EOF, CAP_END], [CAP_END, CAP_EOF]] {
            let mut t = Readers::default();
            assert_eq!(confined(&mut t, CAP_PACKET, &3u32.to_le_bytes()), (0, 2));
            assert!(!t.grant(1, false));
            assert_eq!(confined(&mut t, CAP_ITEM, &[]), (0, 0));
            assert!(t.grant(1, false) && !t.grant(1, false));
            assert_eq!(confined(&mut t, CAP_NEXT, &[]), (0, 1));
            assert_eq!(confined(&mut t, ends[0], &[]), (0, 0));
            assert!(!t.grant(1, true));
            assert_eq!(confined(&mut t, ends[1], &[]), (0, 0));
            assert!(t.grant(1, true));
            t.remove(1);
            assert!(!t.grant(1, true) && t.live.is_empty() && t.held == 0);
        }
    }

    #[test]
    fn confined_packet_errors_are_terminal() {
        let packet = |n: u32| (CAP_PACKET, n.to_le_bytes().to_vec());
        let step = |phase| (phase, Vec::new());
        for (observations, reason) in [
            (vec![packet(5)], Stop::Staging),
            (vec![packet(2), packet(4)], Stop::Bytes),
            (vec![packet(0), packet(4), step(CAP_NEXT)], Stop::Chunks),
            (vec![packet(1), step(CAP_ITEM), step(CAP_ITEM)], Stop::Items),
            (vec![step(CAP_ITEM)], Stop::State),
            (vec![step(CAP_NEXT)], Stop::State),
            (vec![packet(3), step(CAP_END)], Stop::Unread),
            (vec![packet(3), step(CAP_EOF)], Stop::State),
            (vec![packet(3), packet(1)], Stop::State),
            (vec![packet(1), step(CAP_END), packet(1)], Stop::Unread),
            (vec![step(CAP_EOF), packet(1)], Stop::State),
            (vec![step(CAP_EOF), step(CAP_EOF)], Stop::State),
            (vec![(CAP_PACKET, vec![1; 3])], Stop::State),
            (vec![(CAP_EOF, vec![0])], Stop::State),
        ] {
            let mut t = Readers::default();
            let (last, prefix) = observations.split_last().unwrap();
            for (phase, data) in prefix {
                assert_eq!(confined(&mut t, *phase, data).0, 0);
                if *phase == CAP_ITEM {
                    assert!(t.grant(1, false));
                }
            }
            assert_eq!(confined(&mut t, last.0, &last.1).0, reason as u8);
            assert_eq!(confined(&mut t, CAP_END, &[]).0, Stop::State as u8);
            assert!(!t.grant(1, false) && !t.grant(1, true));
        }
    }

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
