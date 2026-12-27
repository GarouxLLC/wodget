//! Verified response-stream budget sub-machine. A stream is opened with a
//! chunk-count and total-byte budget (`0` means uncapped, still overflow-safe).
//! `StreamSealed` is reachable only after a genuine browser EOF following a
//! sequence of chunks that all stayed within budget. Mapping real browser
//! reader events onto `StreamEvent` remains an explicit runtime premise.
use vstd::prelude::*;

verus! {

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum StreamEvent {
    StreamChunk { len: usize },
    /// `browser_eof` is true only for a reader `done` result, never for an
    /// abort, cancellation, network error or host-side truncation.
    StreamEof { browser_eof: bool },
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum StreamVerdict {
    StreamAccepted { chunks: usize, bytes: usize },
    StreamSealed { chunks: usize, bytes: usize },
    StreamRejected,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum StreamPhase { Open, Sealed, Failed }

/// `0` is the explicit uncapped budget.
pub open spec fn within(cap: usize, value: nat) -> bool { cap == 0 || value <= cap }

pub open spec fn all_chunks(events: Seq<StreamEvent>) -> bool {
    forall|i: int| 0 <= i < events.len() ==> (#[trigger] events[i]) is StreamChunk
}

pub open spec fn chunk_len(event: StreamEvent) -> nat {
    match event { StreamEvent::StreamChunk { len } => len as nat, _ => 0 }
}

pub open spec fn chunk_bytes(events: Seq<StreamEvent>) -> nat
    decreases events.len(),
{
    if events.len() == 0 { 0 } else { chunk_bytes(events.drop_last()) + chunk_len(events.last()) }
}

/// The only admissible sealed history: every prior event is a chunk, the chunk
/// count and byte total are within budget, and the final event is a genuine EOF.
pub open spec fn sealed_history(max_chunks: usize, max_bytes: usize, events: Seq<StreamEvent>) -> bool {
    events.len() > 0
    && events.last() == (StreamEvent::StreamEof { browser_eof: true })
    && all_chunks(events.drop_last())
    && within(max_chunks, events.drop_last().len())
    && within(max_bytes, chunk_bytes(events.drop_last()))
}

/// Fields are private: callers cannot forge a sealed phase or counters.
pub struct StreamState {
    max_chunks: usize,
    max_bytes: usize,
    chunks: usize,
    bytes: usize,
    phase: StreamPhase,
    events: Ghost<Seq<StreamEvent>>,
}

impl StreamState {
    pub closed spec fn max_chunks_spec(&self) -> usize { self.max_chunks }
    pub closed spec fn max_bytes_spec(&self) -> usize { self.max_bytes }
    pub closed spec fn chunks_spec(&self) -> usize { self.chunks }
    pub closed spec fn bytes_spec(&self) -> usize { self.bytes }
    pub closed spec fn phase_spec(&self) -> StreamPhase { self.phase }
    pub closed spec fn events(&self) -> Seq<StreamEvent> { self.events@ }

    pub closed spec fn inv(&self) -> bool {
        match self.phase {
            StreamPhase::Open => all_chunks(self.events@)
                && self.chunks as int == self.events@.len()
                && self.bytes as nat == chunk_bytes(self.events@)
                && within(self.max_chunks, self.chunks as nat)
                && within(self.max_bytes, self.bytes as nat),
            StreamPhase::Sealed => sealed_history(self.max_chunks, self.max_bytes, self.events@)
                && self.chunks as int == self.events@.len() - 1
                && self.bytes as nat == chunk_bytes(self.events@.drop_last()),
            StreamPhase::Failed => true,
        }
    }

    pub fn new(max_chunks: usize, max_bytes: usize) -> (stream: Self)
        ensures stream.inv(), stream.phase_spec() == StreamPhase::Open,
            stream.events() == Seq::<StreamEvent>::empty(),
            stream.chunks_spec() == 0, stream.bytes_spec() == 0,
            stream.max_chunks_spec() == max_chunks, stream.max_bytes_spec() == max_bytes,
    {
        StreamState { max_chunks, max_bytes, chunks: 0, bytes: 0, phase: StreamPhase::Open,
            events: Ghost(Seq::empty()) }
    }

    pub fn phase(&self) -> (phase: StreamPhase)
        ensures phase == self.phase_spec(),
    {
        self.phase
    }

    pub fn chunks(&self) -> (chunks: usize)
        ensures chunks == self.chunks_spec(),
    {
        self.chunks
    }

    pub fn bytes(&self) -> (bytes: usize)
        ensures bytes == self.bytes_spec(),
    {
        self.bytes
    }

    /// Admit one response chunk of `len` bytes. Counters are monotonic and
    /// never wrap; a budget or overflow violation fails the stream permanently.
    pub fn chunk(&mut self, len: usize) -> (verdict: StreamVerdict)
        requires old(self).inv(),
        ensures final(self).inv(),
            final(self).max_chunks_spec() == old(self).max_chunks_spec(),
            final(self).max_bytes_spec() == old(self).max_bytes_spec(),
            final(self).chunks_spec() >= old(self).chunks_spec(),
            final(self).bytes_spec() >= old(self).bytes_spec(),
            !(verdict is StreamSealed),
            old(self).phase_spec() != StreamPhase::Open ==> verdict == StreamVerdict::StreamRejected
                && final(self).phase_spec() == old(self).phase_spec()
                && final(self).events() == old(self).events(),
            verdict is StreamAccepted ==> old(self).phase_spec() == StreamPhase::Open
                && final(self).phase_spec() == StreamPhase::Open
                && final(self).events() == old(self).events().push(StreamEvent::StreamChunk { len })
                && final(self).chunks_spec() == old(self).chunks_spec() + 1
                && final(self).bytes_spec() == old(self).bytes_spec() + len
                && verdict == (StreamVerdict::StreamAccepted { chunks: final(self).chunks_spec(),
                    bytes: final(self).bytes_spec() }),
            verdict == StreamVerdict::StreamRejected && old(self).phase_spec() == StreamPhase::Open
                ==> final(self).phase_spec() == StreamPhase::Failed,
    {
        if !matches!(self.phase, StreamPhase::Open) { return StreamVerdict::StreamRejected; }
        let ghost before = self.events@;
        let ghost event = StreamEvent::StreamChunk { len };
        if self.chunks == usize::MAX || len > usize::MAX - self.bytes {
            self.phase = StreamPhase::Failed;
            self.events = Ghost(before.push(event));
            return StreamVerdict::StreamRejected;
        }
        if self.max_chunks != 0 && self.chunks >= self.max_chunks {
            self.phase = StreamPhase::Failed;
            self.events = Ghost(before.push(event));
            return StreamVerdict::StreamRejected;
        }
        if self.max_bytes != 0 && self.bytes + len > self.max_bytes {
            self.phase = StreamPhase::Failed;
            self.events = Ghost(before.push(event));
            return StreamVerdict::StreamRejected;
        }
        self.chunks += 1;
        self.bytes += len;
        self.events = Ghost(before.push(event));
        proof {
            assert(self.events@.drop_last() =~= before);
            assert forall|i: int| 0 <= i < self.events@.len() implies
                (#[trigger] self.events@[i]) is StreamChunk by {
                if i < before.len() { assert(self.events@[i] == before[i]); }
            }
        }
        StreamVerdict::StreamAccepted { chunks: self.chunks, bytes: self.bytes }
    }

    /// End of stream. Only a genuine browser EOF on an open, in-budget stream
    /// seals it; any other end fails the stream.
    pub fn eof(&mut self, browser_eof: bool) -> (verdict: StreamVerdict)
        requires old(self).inv(),
        ensures final(self).inv(),
            final(self).max_chunks_spec() == old(self).max_chunks_spec(),
            final(self).max_bytes_spec() == old(self).max_bytes_spec(),
            final(self).chunks_spec() == old(self).chunks_spec(),
            final(self).bytes_spec() == old(self).bytes_spec(),
            !(verdict is StreamAccepted),
            old(self).phase_spec() != StreamPhase::Open ==> verdict == StreamVerdict::StreamRejected
                && final(self).phase_spec() == old(self).phase_spec()
                && final(self).events() == old(self).events(),
            verdict is StreamSealed ==> browser_eof
                && old(self).phase_spec() == StreamPhase::Open
                && final(self).phase_spec() == StreamPhase::Sealed
                && final(self).events() == old(self).events().push(StreamEvent::StreamEof { browser_eof: true })
                && sealed_history(final(self).max_chunks_spec(), final(self).max_bytes_spec(), final(self).events())
                && verdict == (StreamVerdict::StreamSealed { chunks: final(self).chunks_spec(),
                    bytes: final(self).bytes_spec() }),
            !browser_eof ==> !(verdict is StreamSealed),
            !browser_eof && old(self).phase_spec() == StreamPhase::Open
                ==> final(self).phase_spec() == StreamPhase::Failed,
            browser_eof && old(self).phase_spec() == StreamPhase::Open ==> verdict is StreamSealed,
    {
        if !matches!(self.phase, StreamPhase::Open) { return StreamVerdict::StreamRejected; }
        let ghost before = self.events@;
        let ghost event = StreamEvent::StreamEof { browser_eof };
        if !browser_eof {
            self.phase = StreamPhase::Failed;
            self.events = Ghost(before.push(event));
            return StreamVerdict::StreamRejected;
        }
        self.phase = StreamPhase::Sealed;
        self.events = Ghost(before.push(event));
        proof { assert(self.events@.drop_last() =~= before); }
        StreamVerdict::StreamSealed { chunks: self.chunks, bytes: self.bytes }
    }
}

/// FM-04 stream theorem: any reachable sealed stream state has a genuine-EOF,
/// in-budget event history.
pub proof fn sealed_stream_is_genuine(stream: &StreamState)
    requires stream.inv(), stream.phase_spec() == StreamPhase::Sealed,
    ensures sealed_history(stream.max_chunks_spec(), stream.max_bytes_spec(), stream.events()),
        stream.events().last() == (StreamEvent::StreamEof { browser_eof: true }),
{
}

}
