//! Executor-agnostic asynchronous embedded streaming SSR (`stream_page_async`
//! and `stream_page_prepared_async`).
//!
//! Zero mandatory Tokio/Axum dependencies: built exclusively on `std::future::Future`,
//! `std::pin::Pin`, and `std::task` so Tokio, Axum, async-std, smol, or minimal
//! single-threaded test executors can `.await` it natively.
//!
//! Enforces every SSR security and determinism invariant:
//! - Fresh per-request isolated actor and broker state.
//! - Immediate Chunk 1 HTML shell flush before awaiting queries.
//! - Concurrent polling of active queries with per-render and process-wide
//!   non-blocking [`SsrConcurrencyLimiter`] permits.
//! - Bounded output backpressure via [`AsyncSsrOutput`] and [`BoundedChunkChannel`].
//! - Wakeable [`SsrCancellationToken`] propagation on disconnect, render timeout,
//!   actor cancel intent, or host context invalidation.
//! - Post-broker host credential injection ([`AsyncSsrCredentialMode`]),
//!   trusted-host contract correspondence, confined WASM capabilities,
//!   Complete-profile + host resource admission, and dependent queries.

#![forbid(unsafe_code)]

use crate::{
    capabilities::{
        NeutralEvalResult, NormalizedCapRequest, SsrCapabilityRegistry, SsrMediatedFetchError,
        SsrMediatedFetchRequest, SsrTrustedCapability, SsrTrustedContext, TrustedContractKey,
        WasmCapGuard, WasmCapabilityFactory, build_canonical_cap_request,
        build_canonical_fetch_request, check_canonical_request_byte_budget,
        decode_strict_cap_failure, evaluate_neutral_response, get_route_response_limit,
        has_neutral_evaluator, measure_response_headers, resolve_neutral_query_response,
        validate_wasm_cap_pins,
    },
    engine::{ActorEngine, BrokerEngine, InProcessActorEngine, InProcessBrokerEngine},
    host::{
        AsyncSsrCredentialMode, AsyncSsrCredentialProvider, SsrCredentialMode,
        SsrCredentialRequest, SsrHostContext, SsrPageOptions, SsrResourceAdmission,
        SsrResourceAdmissionRequest, validate_and_prepare_credential_headers,
    },
    stream::{
        MAX_SSR_DEADLINE_MS, MAX_SSR_REPLAY_STEPS_CRATE, OpenedBrokerCall, PreparedBundle,
        ReplayEntry, SsrBundle, SsrRequest, SsrStreamReport, build_canonical_query_request,
        build_ssr_context_for_bases, clamp_remaining_budget, finalize_trusted_host_outcome,
        find_actor_grant, find_approved_cap, find_approved_trust, format_final_chunk,
        format_shell_chunk, format_update_chunk_string, is_actor_host_op_authorized,
        is_safe_dom_prefix, is_ssr_deferred_host_adapter, parse_route_url, resolve_actor_name,
        resolve_binding_name, route_response_limit, validate_wir_header,
    },
    transport::{
        SsrHttpOutcome, SsrHttpRequest, SsrHttpResponse, SsrQueryOutcome, SsrQueryRequest,
        SsrTransport, http_refusal_code,
    },
};
use actor_wasm_runtime::{
    ir_bin::{
        CAP_NEEDS_WIR, CAP_SSR_HTML, ERR_RUNTIME, EffectIntent, OP_MUTATION, OP_QUERY, OP_STREAM,
        SsrChunk, SsrResponseFrame, decode_ssr_frame_with_profile,
        encode::{
            encode_deliver_error, encode_deliver_response, encode_deliver_tagged_response,
            encode_ssr_context,
        },
    },
    value::ValueProfile as RuntimeValueProfile,
};
use fetch_boundary_checked::dispatch::Request as BrokerRequest;
use gateway_capability_wasm::engine::{
    ERR_LIMIT_EXCEEDED, STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_NEED_TRANSPORT, STATUS_OK,
};
use serde_json::Value as JsonValue;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, VecDeque},
    fmt,
    future::{Future, poll_fn},
    io,
    pin::Pin,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant},
};
use wodget::wasm::{CapabilityBindingEntry, NeutralResponseRule, RouteRule};

const DEFAULT_MAX_ASYNC_CONCURRENCY: usize = 16;

// ============================================================================
// Executor-Agnostic Process-Wide Deadline Waker
// ============================================================================

struct TimerEntry {
    deadline: Instant,
    id: u64,
    waker: Waker,
}

impl PartialEq for TimerEntry {
    fn eq(&self, other: &Self) -> bool {
        self.deadline == other.deadline && self.id == other.id
    }
}

impl Eq for TimerEntry {}

impl PartialOrd for TimerEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TimerEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.deadline
            .cmp(&other.deadline)
            .then_with(|| self.id.cmp(&other.id))
    }
}

struct TimerWheel {
    heap: Mutex<BinaryHeap<Reverse<TimerEntry>>>,
    cv: Condvar,
    next_id: AtomicU64,
}

fn global_timer_wheel() -> &'static TimerWheel {
    static WHEEL: OnceLock<TimerWheel> = OnceLock::new();
    WHEEL.get_or_init(|| {
        let wheel = TimerWheel {
            heap: Mutex::new(BinaryHeap::new()),
            cv: Condvar::new(),
            next_id: AtomicU64::new(1),
        };
        let _ = thread::Builder::new()
            .name("wodget-ssr-timer".to_owned())
            .spawn(move || {
                let w = global_timer_wheel();
                let mut guard = match w.heap.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                loop {
                    let now = Instant::now();
                    let mut due = Vec::new();
                    while let Some(Reverse(top)) = guard.peek() {
                        if top.deadline <= now {
                            if let Some(Reverse(entry)) = guard.pop() {
                                due.push(entry.waker);
                            }
                        } else {
                            break;
                        }
                    }
                    if !due.is_empty() {
                        drop(guard);
                        for waker in due {
                            waker.wake();
                        }
                        guard = match w.heap.lock() {
                            Ok(g) => g,
                            Err(e) => e.into_inner(),
                        };
                        continue;
                    }
                    let next_wait = guard.peek().map(|Reverse(top)| {
                        top.deadline.saturating_duration_since(Instant::now())
                    });
                    guard = match next_wait {
                        Some(dur) if !dur.is_zero() => match w.cv.wait_timeout(guard, dur) {
                            Ok((g, _)) => g,
                            Err(e) => e.into_inner().0,
                        },
                        Some(_) => guard,
                        None => match w.cv.wait(guard) {
                            Ok(g) => g,
                            Err(e) => e.into_inner(),
                        },
                    };
                }
            });
        wheel
    })
}

fn schedule_deadline_wake(deadline: Instant, waker: &Waker) {
    let now = Instant::now();
    if deadline <= now {
        waker.wake_by_ref();
        return;
    }
    let wheel = global_timer_wheel();
    let id = wheel.next_id.fetch_add(1, Ordering::Relaxed);
    let mut guard = match wheel.heap.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    let should_notify = guard
        .peek()
        .is_none_or(|Reverse(top)| deadline < top.deadline);
    guard.push(Reverse(TimerEntry {
        deadline,
        id,
        waker: waker.clone(),
    }));
    if should_notify {
        wheel.cv.notify_one();
    }
}

// ============================================================================
// Wakeable Cancellation Token
// ============================================================================

struct CancellationInner {
    cancelled: AtomicBool,
    wakers: Mutex<Vec<Waker>>,
}

/// Cloneable, wakeable cancellation token propagated to async transports,
/// credential providers, concurrency permit waiters, and trusted capabilities.
#[derive(Clone)]
pub struct SsrCancellationToken {
    inner: Arc<CancellationInner>,
}

impl Default for SsrCancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for SsrCancellationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SsrCancellationToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl SsrCancellationToken {
    /// Creates a fresh uncancelled token.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(CancellationInner {
                cancelled: AtomicBool::new(false),
                wakers: Mutex::new(Vec::new()),
            }),
        }
    }

    /// Signals cancellation and wakes every task awaiting [`Self::cancelled`].
    pub fn cancel(&self) {
        if !self.inner.cancelled.swap(true, Ordering::AcqRel) {
            let wakers = {
                let mut guard = match self.inner.wakers.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                std::mem::take(&mut *guard)
            };
            for waker in wakers {
                waker.wake();
            }
        }
    }

    /// Returns `true` if cancellation has been signaled.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// Registers `waker` to be woken when [`Self::cancel`] is called.
    pub fn register_waker(&self, waker: &Waker) {
        if self.is_cancelled() {
            waker.wake_by_ref();
            return;
        }
        let mut guard = match self.inner.wakers.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        if self.is_cancelled() {
            drop(guard);
            waker.wake_by_ref();
            return;
        }
        if !guard.iter().any(|w| w.will_wake(waker)) {
            guard.push(waker.clone());
        }
    }

    /// Returns a future that resolves once [`Self::cancel`] has been called.
    pub fn cancelled(&self) -> CancelledFuture {
        CancelledFuture {
            token: self.clone(),
        }
    }
}

/// Future returned by [`SsrCancellationToken::cancelled`].
pub struct CancelledFuture {
    token: SsrCancellationToken,
}

impl Future for CancelledFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.token.is_cancelled() {
            return Poll::Ready(());
        }
        self.token.register_waker(cx.waker());
        if self.token.is_cancelled() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

// ============================================================================
// Executor-Agnostic Async Concurrency Limiter
// ============================================================================

struct LimiterState {
    available: usize,
    waiters: VecDeque<(u64, Waker)>,
    next_id: u64,
}

/// Non-blocking, executor-agnostic async concurrency limiter for process-wide
/// and per-render query concurrency caps (zero blocking OS threads).
pub struct SsrConcurrencyLimiter {
    limit: usize,
    in_use: AtomicUsize,
    state: Mutex<LimiterState>,
}

impl fmt::Debug for SsrConcurrencyLimiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SsrConcurrencyLimiter")
            .field("limit", &self.limit)
            .field("in_use", &self.in_use())
            .finish()
    }
}

/// RAII concurrency permit released automatically when dropped.
pub struct SsrConcurrencyPermit {
    limiter: Arc<SsrConcurrencyLimiter>,
}

impl Drop for SsrConcurrencyPermit {
    fn drop(&mut self) {
        self.limiter.release();
    }
}

impl SsrConcurrencyLimiter {
    /// Creates a new limiter permitting at most `limit.max(1)` concurrent operations.
    pub fn new(limit: usize) -> Arc<Self> {
        let limit = limit.max(1);
        Arc::new(Self {
            limit,
            in_use: AtomicUsize::new(0),
            state: Mutex::new(LimiterState {
                available: limit,
                waiters: VecDeque::new(),
                next_id: 1,
            }),
        })
    }

    /// Returns the configured maximum concurrency.
    pub const fn limit(&self) -> usize {
        self.limit
    }

    /// Returns the number of currently active permits.
    pub fn in_use(&self) -> usize {
        self.in_use.load(Ordering::Acquire)
    }

    /// Attempts to acquire a permit immediately without waiting.
    pub fn try_acquire(self: &Arc<Self>) -> Option<SsrConcurrencyPermit> {
        let mut guard = match self.state.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        if guard.available > 0 {
            guard.available -= 1;
            self.in_use.fetch_add(1, Ordering::AcqRel);
            Some(SsrConcurrencyPermit {
                limiter: Arc::clone(self),
            })
        } else {
            None
        }
    }

    /// Asynchronously awaits a concurrency permit, returning `None` immediately
    /// if `cancel` is triggered while waiting.
    pub fn acquire_async(
        self: &Arc<Self>,
        cancel: SsrCancellationToken,
    ) -> AcquirePermitFuture {
        AcquirePermitFuture {
            limiter: Arc::clone(self),
            cancel,
            waiter_id: None,
        }
    }

    fn release(&self) {
        let next_waker = {
            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            guard.available = guard.available.saturating_add(1).min(self.limit);
            self.in_use.fetch_sub(1, Ordering::AcqRel);
            guard.waiters.pop_front().map(|(_, w)| w)
        };
        if let Some(waker) = next_waker {
            waker.wake();
        }
    }
}

/// Future returned by [`SsrConcurrencyLimiter::acquire_async`].
pub struct AcquirePermitFuture {
    limiter: Arc<SsrConcurrencyLimiter>,
    cancel: SsrCancellationToken,
    waiter_id: Option<u64>,
}

impl Future for AcquirePermitFuture {
    type Output = Option<SsrConcurrencyPermit>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if this.cancel.is_cancelled() {
            return Poll::Ready(None);
        }
        let mut guard = match this.limiter.state.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        if guard.available > 0 {
            guard.available -= 1;
            if let Some(id) = this.waiter_id.take() {
                guard.waiters.retain(|(wid, _)| *wid != id);
            }
            this.limiter.in_use.fetch_add(1, Ordering::AcqRel);
            return Poll::Ready(Some(SsrConcurrencyPermit {
                limiter: Arc::clone(&this.limiter),
            }));
        }
        let wid = match this.waiter_id {
            Some(id) => {
                guard.waiters.retain(|(existing, _)| *existing != id);
                id
            }
            None => {
                let id = guard.next_id;
                guard.next_id = guard.next_id.wrapping_add(1);
                this.waiter_id = Some(id);
                id
            }
        };
        guard.waiters.push_back((wid, cx.waker().clone()));
        drop(guard);
        this.cancel.register_waker(cx.waker());
        if this.cancel.is_cancelled() {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    }
}

impl Drop for AcquirePermitFuture {
    fn drop(&mut self) {
        if let Some(id) = self.waiter_id.take() {
            let mut guard = match self.limiter.state.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            guard.waiters.retain(|(wid, _)| *wid != id);
        }
    }
}

// ============================================================================
// Async Output Sink & Bounded Backpressure Channel
// ============================================================================

/// Executor-agnostic asynchronous output sink for chunked SSR streaming.
pub trait AsyncSsrOutput: Send {
    /// Writes one framed HTML/template/replay chunk with async backpressure.
    fn write_chunk<'a>(
        &'a mut self,
        chunk: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>>;

    /// Flushes buffered chunks toward the client transport.
    fn flush<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>>;
}

/// In-memory [`AsyncSsrOutput`] recording each flushed chunk and its timestamp.
#[derive(Clone, Debug, Default)]
pub struct VecAsyncOutput {
    chunks: Vec<(Instant, Vec<u8>)>,
    total_bytes: usize,
}

impl VecAsyncOutput {
    /// Creates an empty chunk recorder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns recorded `(timestamp, chunk_bytes)` entries.
    pub fn chunks(&self) -> &[(Instant, Vec<u8>)] {
        &self.chunks
    }

    /// Concatenates all emitted chunks into one byte buffer.
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.total_bytes);
        for (_, c) in &self.chunks {
            out.extend_from_slice(c);
        }
        out
    }

    /// Concatenates all emitted chunks as a UTF-8 HTML string.
    pub fn into_string(self) -> Result<String, std::string::FromUtf8Error> {
        String::from_utf8(self.bytes())
    }
}

impl AsyncSsrOutput for VecAsyncOutput {
    fn write_chunk<'a>(
        &'a mut self,
        chunk: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>> {
        self.total_bytes = self.total_bytes.saturating_add(chunk.len());
        self.chunks.push((Instant::now(), chunk));
        Box::pin(async { Ok(()) })
    }

    fn flush<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

struct BoundedChannelInner {
    capacity: usize,
    queue: VecDeque<Vec<u8>>,
    closed_tx: bool,
    closed_rx: bool,
    tx_wakers: Vec<Waker>,
    rx_wakers: Vec<Waker>,
}

/// Sender half of [`bounded_chunk_channel`] implementing [`AsyncSsrOutput`] with
/// strict bounded buffering and async backpressure.
pub struct BoundedChunkSender {
    inner: Arc<Mutex<BoundedChannelInner>>,
}

/// Receiver half of [`bounded_chunk_channel`] for streaming HTTP response bodies.
pub struct BoundedChunkReceiver {
    inner: Arc<Mutex<BoundedChannelInner>>,
}

/// Creates a bounded executor-agnostic async chunk channel with `capacity >= 1`.
pub fn bounded_chunk_channel(capacity: usize) -> (BoundedChunkSender, BoundedChunkReceiver) {
    let inner = Arc::new(Mutex::new(BoundedChannelInner {
        capacity: capacity.max(1),
        queue: VecDeque::new(),
        closed_tx: false,
        closed_rx: false,
        tx_wakers: Vec::new(),
        rx_wakers: Vec::new(),
    }));
    (
        BoundedChunkSender {
            inner: Arc::clone(&inner),
        },
        BoundedChunkReceiver { inner },
    )
}

impl Drop for BoundedChunkSender {
    fn drop(&mut self) {
        let rx_wakers = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            guard.closed_tx = true;
            std::mem::take(&mut guard.rx_wakers)
        };
        for w in rx_wakers {
            w.wake();
        }
    }
}

impl Drop for BoundedChunkReceiver {
    fn drop(&mut self) {
        self.close();
    }
}

impl BoundedChunkReceiver {
    /// Closes the receiver, waking any blocked sender with `BrokenPipe`.
    pub fn close(&self) {
        let tx_wakers = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            guard.closed_rx = true;
            std::mem::take(&mut guard.tx_wakers)
        };
        for w in tx_wakers {
            w.wake();
        }
    }

    /// Attempts to pop one chunk immediately without suspending.
    pub fn try_recv(&self) -> Option<Vec<u8>> {
        let (chunk, tx_wakers) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            let chunk = guard.queue.pop_front();
            let wakers = if chunk.is_some() {
                std::mem::take(&mut guard.tx_wakers)
            } else {
                Vec::new()
            };
            (chunk, wakers)
        };
        for w in tx_wakers {
            w.wake();
        }
        chunk
    }

    /// Returns the number of chunks currently buffered in the channel.
    pub fn buffered_len(&self) -> usize {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        guard.queue.len()
    }

    /// Awaits the next chunk, returning `None` when the sender has closed and
    /// all buffered chunks have been drained.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        poll_fn(|cx| {
            let (result, tx_wakers) = {
                let mut guard = match self.inner.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                if let Some(chunk) = guard.queue.pop_front() {
                    let wakers = std::mem::take(&mut guard.tx_wakers);
                    (Poll::Ready(Some(chunk)), wakers)
                } else if guard.closed_tx {
                    (Poll::Ready(None), Vec::new())
                } else {
                    if !guard.rx_wakers.iter().any(|w| w.will_wake(cx.waker())) {
                        guard.rx_wakers.push(cx.waker().clone());
                    }
                    (Poll::Pending, Vec::new())
                }
            };
            for w in tx_wakers {
                w.wake();
            }
            result
        })
        .await
    }
}

impl AsyncSsrOutput for BoundedChunkSender {
    fn write_chunk<'a>(
        &'a mut self,
        chunk: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>> {
        let inner = Arc::clone(&self.inner);
        let mut pending_chunk = Some(chunk);
        Box::pin(poll_fn(move |cx| {
            let (result, rx_wakers) = {
                let mut guard = match inner.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                if guard.closed_rx {
                    (
                        Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "SSR output consumer disconnected",
                        ))),
                        Vec::new(),
                    )
                } else if guard.queue.len() < guard.capacity {
                    if let Some(c) = pending_chunk.take() {
                        guard.queue.push_back(c);
                    }
                    let wakers = std::mem::take(&mut guard.rx_wakers);
                    (Poll::Ready(Ok(())), wakers)
                } else {
                    if !guard.tx_wakers.iter().any(|w| w.will_wake(cx.waker())) {
                        guard.tx_wakers.push(cx.waker().clone());
                    }
                    (Poll::Pending, Vec::new())
                }
            };
            for w in rx_wakers {
                w.wake();
            }
            result
        }))
    }

    fn flush<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let closed = {
                let guard = match inner.lock() {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                };
                guard.closed_rx
            };
            if closed {
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "SSR output consumer disconnected",
                ))
            } else {
                Ok(())
            }
        })
    }
}

// ============================================================================
// Async Transport & Trusted Capability Traits
// ============================================================================

/// Executor-agnostic asynchronous read-only SSR transport.
pub trait AsyncSsrTransport: Send + Sync {
    /// Executes one broker-approved HTTP request asynchronously.
    fn execute_http_async<'a>(
        &'a self,
        req: SsrHttpRequest,
        cancel: SsrCancellationToken,
    ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>>;

    /// Executes one legacy broker-approved query asynchronously (defaults to `Defer`).
    fn execute_query_async<'a>(
        &'a self,
        _req: SsrQueryRequest,
        _cancel: SsrCancellationToken,
    ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
        Box::pin(async { SsrQueryOutcome::Defer })
    }

    /// Returns `true` when this transport intentionally defers all SSR queries.
    fn defers_all_queries(&self) -> bool {
        false
    }

    /// Optional viewer JSON fallback for `session_info` / host viewer ops.
    fn current_viewer(&self) -> Option<String> {
        None
    }
}

/// Adapts any synchronous [`SsrTransport`] to [`AsyncSsrTransport`].
#[derive(Clone)]
pub struct SyncTransportAdapter {
    inner: Arc<dyn SsrTransport>,
}

impl SyncTransportAdapter {
    /// Wraps a synchronous transport for use with [`stream_page_async`].
    pub fn new(inner: Arc<dyn SsrTransport>) -> Self {
        Self { inner }
    }
}

impl AsyncSsrTransport for SyncTransportAdapter {
    fn execute_http_async<'a>(
        &'a self,
        req: SsrHttpRequest,
        cancel: SsrCancellationToken,
    ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if cancel.is_cancelled() {
                return SsrHttpOutcome::Error {
                    code: "cancelled".to_owned(),
                    message: "SSR request cancelled".to_owned(),
                };
            }
            inner.execute_http(&req)
        })
    }

    fn execute_query_async<'a>(
        &'a self,
        req: SsrQueryRequest,
        cancel: SsrCancellationToken,
    ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if cancel.is_cancelled() {
                return SsrQueryOutcome::Error {
                    code: "cancelled".to_owned(),
                    message: "SSR request cancelled".to_owned(),
                };
            }
            inner.execute_query(&req)
        })
    }

    fn defers_all_queries(&self) -> bool {
        self.inner.defers_all_queries()
    }

    fn current_viewer(&self) -> Option<String> {
        self.inner.current_viewer()
    }
}

/// Async broker-mediated HTTP fetcher injected into [`AsyncSsrTrustedContext`].
pub trait AsyncSsrMediatedFetcher: Send + Sync {
    /// Executes one broker-mediated HTTP fetch asynchronously.
    fn fetch_async<'a>(
        &'a self,
        req: SsrMediatedFetchRequest,
    ) -> Pin<Box<dyn Future<Output = Result<SsrHttpResponse, SsrMediatedFetchError>> + Send + 'a>>;
}

/// Owned execution context handed to [`AsyncSsrTrustedCapability::invoke_async`].
pub struct AsyncSsrTrustedContext {
    pub operation: String,
    pub binding: String,
    pub export_id: Option<String>,
    pub source_digest: Option<String>,
    pub binding_digest: Option<String>,
    pub plan_digest: Option<String>,
    pub actor_name: String,
    pub effect_id: u32,
    pub arg_json: String,
    pub route: RouteRule,
    pub expected_completions: Vec<NeutralResponseRule>,
    pub host_context: Option<SsrHostContext>,
    pub remaining_deadline: Duration,
    pub cancel: SsrCancellationToken,
    pub credential_mode: AsyncSsrCredentialMode,
    pub fetcher: Arc<dyn AsyncSsrMediatedFetcher>,
}

/// Executor-agnostic asynchronous host-registered trusted SSR capability (`trust == "trusted_host"`).
pub trait AsyncSsrTrustedCapability: Send + Sync {
    /// Executes the trusted capability asynchronously.
    fn invoke_async(
        &self,
        ctx: AsyncSsrTrustedContext,
    ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>>;
}

/// Adapts a synchronous [`SsrTrustedCapability`] (that does not call `ctx.fetcher`
/// across await points) into an [`AsyncSsrTrustedCapability`].
struct SyncTrustedCapabilityAdapter {
    inner: Arc<dyn SsrTrustedCapability>,
}

impl AsyncSsrTrustedCapability for SyncTrustedCapabilityAdapter {
    fn invoke_async(
        &self,
        ctx: AsyncSsrTrustedContext,
    ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let cancel_flag = Arc::new(AtomicBool::new(ctx.cancel.is_cancelled()));
            let cred_mode = match &ctx.credential_mode {
                AsyncSsrCredentialMode::None => SsrCredentialMode::None,
                AsyncSsrCredentialMode::InProcessAuthorized => {
                    SsrCredentialMode::InProcessAuthorized
                }
                AsyncSsrCredentialMode::HttpHeaders(_) => SsrCredentialMode::None,
            };
            let mut no_sync_fetch = |_req: SsrMediatedFetchRequest| {
                Err(SsrMediatedFetchError::Denied(
                    "sync trusted capability cannot perform mediated fetch inside async SSR without AsyncSsrTrustedCapability"
                        .to_owned(),
                ))
            };
            let deadline_ms = ctx
                .remaining_deadline
                .as_millis()
                .min(u128::from(u64::MAX)) as u64;
            let mut sync_ctx = SsrTrustedContext {
                operation: &ctx.operation,
                binding: &ctx.binding,
                export_id: ctx.export_id.as_deref(),
                source_digest: ctx.source_digest.as_deref(),
                binding_digest: ctx.binding_digest.as_deref(),
                plan_digest: ctx.plan_digest.as_deref(),
                actor_name: &ctx.actor_name,
                effect_id: ctx.effect_id,
                arg_json: &ctx.arg_json,
                route: &ctx.route,
                expected_completions: &ctx.expected_completions,
                host: ctx.host_context.as_ref(),
                host_context: ctx.host_context.as_ref(),
                remaining_deadline: ctx.remaining_deadline,
                deadline_ms,
                cancelled: cancel_flag,
                credential_mode: &cred_mode,
                fetcher: &mut no_sync_fetch,
            };
            inner.invoke(&mut sync_ctx)
        })
    }
}

/// Registry of asynchronous `trusted_host` and `confined_wasm` SSR capabilities.
#[derive(Clone, Default)]
pub struct AsyncSsrCapabilityRegistry {
    trusted_contracts: BTreeMap<TrustedContractKey, Arc<dyn AsyncSsrTrustedCapability>>,
    trusted: BTreeMap<String, Arc<dyn AsyncSsrTrustedCapability>>,
    wasm: BTreeMap<String, Arc<dyn WasmCapabilityFactory>>,
}

impl fmt::Debug for AsyncSsrCapabilityRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncSsrCapabilityRegistry")
            .field(
                "trusted_contract_keys",
                &self.trusted_contracts.keys().collect::<Vec<_>>(),
            )
            .field("trusted_keys", &self.trusted.keys().collect::<Vec<_>>())
            .field("wasm_keys", &self.wasm.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl AsyncSsrCapabilityRegistry {
    /// Creates an empty async capability registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an async `trusted_host` capability under exact contract correspondence.
    pub fn register_trusted_contract(
        mut self,
        binding: impl Into<String>,
        export_id: impl Into<String>,
        binding_digest: impl Into<String>,
        cap: Arc<dyn AsyncSsrTrustedCapability>,
    ) -> Self {
        let key = TrustedContractKey::new(binding, export_id, binding_digest);
        self.trusted_contracts.insert(key, cap);
        self
    }

    /// Registers an async `trusted_host` capability under a full [`TrustedContractKey`].
    pub fn register_trusted_contract_key(
        mut self,
        mut key: TrustedContractKey,
        cap: Arc<dyn AsyncSsrTrustedCapability>,
    ) -> Self {
        key.binding_digest = key.binding_digest.to_ascii_lowercase();
        key.plan_digest = key.plan_digest.map(|d| d.to_ascii_lowercase());
        self.trusted_contracts.insert(key, cap);
        self
    }

    /// Registers an async `trusted_host` capability under `binding_or_op`.
    pub fn register_trusted<C>(mut self, binding_or_op: impl Into<String>, cap: C) -> Self
    where
        C: AsyncSsrTrustedCapability + 'static,
    {
        self.trusted.insert(binding_or_op.into(), Arc::new(cap));
        self
    }

    /// Registers an `Arc`-wrapped async `trusted_host` capability.
    pub fn register_trusted_arc(
        mut self,
        binding_or_op: impl Into<String>,
        cap: Arc<dyn AsyncSsrTrustedCapability>,
    ) -> Self {
        self.trusted.insert(binding_or_op.into(), cap);
        self
    }

    /// Registers a synchronous [`SsrTrustedCapability`] adapted for async SSR
    /// (for pure in-process trusted capabilities that do not call `ctx.fetcher`).
    pub fn register_sync_trusted(
        mut self,
        binding_or_op: impl Into<String>,
        cap: Arc<dyn SsrTrustedCapability>,
    ) -> Self {
        self.trusted.insert(
            binding_or_op.into(),
            Arc::new(SyncTrustedCapabilityAdapter { inner: cap }),
        );
        self
    }

    /// Registers a `confined_wasm` factory under `binding_or_op`.
    pub fn register_wasm<F>(mut self, binding_or_op: impl Into<String>, factory: F) -> Self
    where
        F: WasmCapabilityFactory + 'static,
    {
        self.wasm.insert(binding_or_op.into(), Arc::new(factory));
        self
    }

    /// Registers an `Arc`-wrapped `confined_wasm` factory.
    pub fn register_wasm_arc(
        mut self,
        binding_or_op: impl Into<String>,
        factory: Arc<dyn WasmCapabilityFactory>,
    ) -> Self {
        self.wasm.insert(binding_or_op.into(), factory);
        self
    }

    /// Looks up an async `trusted_host` capability checking contract keys first.
    pub fn lookup_trusted_for_contract(
        &self,
        approved: Option<&CapabilityBindingEntry>,
        route: &RouteRule,
        operation: &str,
    ) -> Option<Arc<dyn AsyncSsrTrustedCapability>> {
        if let Some(cap_entry) = approved
            && let Some(export_id) = route.export.as_deref().filter(|s| !s.is_empty())
            && let Some(binding_digest) = cap_entry
                .binding_digest
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let norm_digest = binding_digest.to_ascii_lowercase();
            if let Some(plan_digest) = route
                .plan_digest
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let exact_plan_key = TrustedContractKey {
                    binding: cap_entry.binding.clone(),
                    export_id: export_id.to_owned(),
                    binding_digest: norm_digest.clone(),
                    plan_digest: Some(plan_digest.to_ascii_lowercase()),
                };
                if let Some(cap) = self.trusted_contracts.get(&exact_plan_key) {
                    return Some(Arc::clone(cap));
                }
            }
            let contract_key = TrustedContractKey {
                binding: cap_entry.binding.clone(),
                export_id: export_id.to_owned(),
                binding_digest: norm_digest,
                plan_digest: None,
            };
            if let Some(cap) = self.trusted_contracts.get(&contract_key) {
                return Some(Arc::clone(cap));
            }
        }

        let binding = approved
            .map(|c| c.binding.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| (!route.binding.is_empty()).then_some(route.binding.as_str()));
        if let Some(b) = binding
            && let Some(cap) = self.trusted.get(b)
        {
            return Some(Arc::clone(cap));
        }
        self.trusted.get(operation).map(Arc::clone)
    }

    /// Looks up a registered `confined_wasm` factory.
    pub fn lookup_wasm(
        &self,
        binding: Option<&str>,
        operation: &str,
    ) -> Option<Arc<dyn WasmCapabilityFactory>> {
        if let Some(b) = binding.filter(|s| !s.is_empty())
            && let Some(factory) = self.wasm.get(b)
        {
            return Some(Arc::clone(factory));
        }
        self.wasm.get(operation).map(Arc::clone)
    }
}

// ============================================================================
// Async Request Configuration
// ============================================================================

/// Per-request configuration for [`stream_page_async`] and
/// [`stream_page_prepared_async`].
#[derive(Clone)]
pub struct AsyncSsrRequest {
    /// Core SSR request metadata, page options, resource admission, and host context.
    pub base: SsrRequest,
    /// Optional async capability registry (checked before `base.capabilities`).
    pub async_capabilities: Option<Arc<AsyncSsrCapabilityRegistry>>,
    /// Async credential injection / authorization mode.
    pub credential_mode: AsyncSsrCredentialMode,
    /// External cancellation token propagated on client disconnect or host abort.
    pub cancellation: SsrCancellationToken,
    /// Per-render maximum concurrent in-flight queries (default `16`).
    pub max_concurrency: usize,
    /// Optional process-wide shared [`SsrConcurrencyLimiter`].
    pub global_limiter: Option<Arc<SsrConcurrencyLimiter>>,
}

impl fmt::Debug for AsyncSsrRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncSsrRequest")
            .field("base", &self.base)
            .field("async_capabilities", &self.async_capabilities)
            .field("credential_mode", &self.credential_mode)
            .field("cancellation", &self.cancellation)
            .field("max_concurrency", &self.max_concurrency)
            .field("global_limiter", &self.global_limiter)
            .finish()
    }
}

impl From<SsrRequest> for AsyncSsrRequest {
    fn from(base: SsrRequest) -> Self {
        let credential_mode = AsyncSsrCredentialMode::from(base.credential_mode.clone());
        Self {
            base,
            async_capabilities: None,
            credential_mode,
            cancellation: SsrCancellationToken::new(),
            max_concurrency: DEFAULT_MAX_ASYNC_CONCURRENCY,
            global_limiter: None,
        }
    }
}

impl AsyncSsrRequest {
    /// Creates a new async SSR request for `(path, query)`.
    pub fn new(path: impl Into<String>, query: impl Into<String>) -> Self {
        Self::from(SsrRequest::new(path, query))
    }

    pub fn with_deadline_ms(mut self, deadline_ms: u64) -> Self {
        self.base = self.base.with_deadline_ms(deadline_ms);
        self
    }

    pub fn with_dom_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.base = self.base.with_dom_prefix(prefix);
        self
    }

    pub fn with_host(mut self, host: SsrHostContext) -> Self {
        self.base = self.base.with_host(host);
        self
    }

    pub fn with_capabilities(
        mut self,
        capabilities: impl Into<Arc<SsrCapabilityRegistry>>,
    ) -> Self {
        self.base = self.base.with_capabilities(capabilities);
        self
    }

    pub fn with_async_capabilities(
        mut self,
        capabilities: impl Into<Arc<AsyncSsrCapabilityRegistry>>,
    ) -> Self {
        self.async_capabilities = Some(capabilities.into());
        self
    }

    pub fn with_page_options(mut self, page_options: SsrPageOptions) -> Self {
        self.base = self.base.with_page_options(page_options);
        self
    }

    pub fn with_autostart(mut self, autostart: bool) -> Self {
        self.base = self.base.with_autostart(autostart);
        self
    }

    pub fn with_bootstrap_module(mut self, module: impl Into<String>) -> Self {
        self.base = self.base.with_bootstrap_module(module);
        self
    }

    pub fn with_stylesheet(mut self, stylesheet: impl Into<String>) -> Self {
        self.base = self.base.with_stylesheet(stylesheet);
        self
    }

    pub fn with_application_base(mut self, base: impl Into<String>) -> Self {
        self.base = self.base.with_application_base(base);
        self
    }

    pub fn with_asset_base(mut self, base: impl Into<String>) -> Self {
        self.base = self.base.with_asset_base(base);
        self
    }

    pub fn with_credential_mode(mut self, mode: AsyncSsrCredentialMode) -> Self {
        self.credential_mode = mode;
        self
    }

    pub fn with_async_credential_provider(
        mut self,
        provider: Arc<dyn AsyncSsrCredentialProvider>,
    ) -> Self {
        self.credential_mode = AsyncSsrCredentialMode::HttpHeaders(provider);
        self
    }

    pub fn with_in_process_authorized(mut self) -> Self {
        self.credential_mode = AsyncSsrCredentialMode::InProcessAuthorized;
        self
    }

    pub fn with_resource_admission(mut self, admission: SsrResourceAdmission) -> Self {
        self.base = self.base.with_resource_admission(admission);
        self
    }

    pub fn with_context_validator<F>(mut self, validator: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.base = self.base.with_context_validator(validator);
        self
    }

    pub fn with_cancellation(mut self, token: SsrCancellationToken) -> Self {
        self.cancellation = token;
        self
    }

    pub fn with_max_concurrency(mut self, max_concurrency: usize) -> Self {
        self.max_concurrency = max_concurrency.max(1);
        self
    }

    pub fn with_global_limiter(mut self, limiter: Arc<SsrConcurrencyLimiter>) -> Self {
        self.global_limiter = Some(limiter);
        self
    }
}

// ============================================================================
// Internal Async Broker Bridge & Credential Injection
// ============================================================================

struct OwnedBrokerSession<B: BrokerEngine> {
    broker: B,
    actor_api_slots: BTreeMap<usize, usize>,
    disposed: bool,
}

impl<B: BrokerEngine> Drop for OwnedBrokerSession<B> {
    fn drop(&mut self) {
        let _ = self.dispose();
    }
}

impl<B: BrokerEngine> OwnedBrokerSession<B> {
    fn initialize_from_encoded(
        mut broker: B,
        init_bytes: &[u8],
        check_bytes: &[u8],
        actor_count: usize,
    ) -> io::Result<Self> {
        let init_rc = broker.init(init_bytes);
        if init_rc != 0 {
            return Err(io::Error::other(format!(
                "broker_init failed with rc={init_rc}"
            )));
        }
        let mut sess = Self {
            broker,
            actor_api_slots: BTreeMap::new(),
            disposed: false,
        };
        let check_rc = sess.broker.check_plan(check_bytes);
        if check_rc != 0 {
            return Err(io::Error::other(format!(
                "broker_check_plan rejected plan with rc={check_rc}"
            )));
        }
        for aid in 1..=actor_count.max(1) {
            sess.ensure_actor_entered(aid)?;
        }
        Ok(sess)
    }

    fn step_frame(
        &mut self,
        frame: &fetch_boundary_checked::mediation::Frame,
    ) -> io::Result<(i32, fetch_boundary_checked::mediation::Observation)> {
        if self.disposed {
            return Ok((0, fetch_boundary_checked::mediation::Observation::Denied));
        }
        let mut buf = Vec::with_capacity(64);
        fetch_broker_wasm::wire::encode_frame(&mut buf, frame);
        let (rc, out) = self.broker.step(&buf);
        if rc < 0 {
            return Err(io::Error::other(format!("broker_step failed rc={rc}")));
        }
        let obs = fetch_broker_wasm::wire::decode_observation(&out)
            .map_err(|e| io::Error::other(format!("broker observation decode failed rc={e}")))?;
        Ok((rc, obs))
    }

    fn ensure_actor_entered(&mut self, actor_id: usize) -> io::Result<usize> {
        if let Some(&slot) = self.actor_api_slots.get(&actor_id) {
            return Ok(slot);
        }
        let frame = fetch_boundary_checked::mediation::Frame {
            caller: fetch_boundary_checked::authority::Owner::Actor {
                actor: actor_id,
                instance: 1,
                generation: 0,
            },
            command: fetch_boundary_checked::mediation::Command::Enter,
        };
        let (_, obs) = self.step_frame(&frame)?;
        match obs {
            fetch_boundary_checked::mediation::Observation::Value { slot } => {
                self.actor_api_slots.insert(actor_id, slot);
                Ok(slot)
            }
            other => Err(io::Error::other(format!(
                "broker Enter failed for actor {actor_id}: {other:?}"
            ))),
        }
    }

    fn open_call(
        &mut self,
        actor_id: usize,
        grant: fetch_boundary_checked::effect_plan::Grant,
        declared_slot: usize,
        approved_slot: usize,
    ) -> io::Result<Option<OpenedBrokerCall>> {
        let api = self.ensure_actor_entered(actor_id)?;
        let frame = fetch_boundary_checked::mediation::Frame {
            caller: fetch_boundary_checked::authority::Owner::Actor {
                actor: actor_id,
                instance: 1,
                generation: 0,
            },
            command: fetch_boundary_checked::mediation::Command::Call {
                api,
                grant,
                declared_slot,
                approved_slot,
                arguments: vec![fetch_boundary_checked::authority::Atom::Data],
            },
        };
        let (_, obs) = self.step_frame(&frame)?;
        match obs {
            fetch_boundary_checked::mediation::Observation::Opened { call, slot } => {
                Ok(Some(OpenedBrokerCall {
                    call,
                    handle: slot,
                    declared_slot,
                    approved_slot,
                }))
            }
            _ => Ok(None),
        }
    }

    fn issue(&mut self, opened: &OpenedBrokerCall, request: BrokerRequest) -> io::Result<bool> {
        let frame = fetch_boundary_checked::mediation::Frame {
            caller: fetch_boundary_checked::authority::Owner::Adapter {
                grant: opened.call.grant,
                instance: opened.call.instance,
                generation: opened.call.generation,
                invocation: opened.call.invocation,
            },
            command: fetch_boundary_checked::mediation::Command::Issue {
                handle: opened.handle,
                invocation: opened.call.invocation,
                declared_slot: opened.declared_slot,
                approved_slot: opened.approved_slot,
                request,
            },
        };
        let (rc, obs) = self.step_frame(&frame)?;
        Ok(rc == i32::from(fetch_broker_wasm::wire::OBS_DISPATCH)
            && matches!(
                obs,
                fetch_boundary_checked::mediation::Observation::Dispatch { .. }
            ))
    }

    fn complete_return(&mut self, opened: &OpenedBrokerCall) -> io::Result<bool> {
        let frame = fetch_boundary_checked::mediation::Frame {
            caller: fetch_boundary_checked::authority::Owner::Adapter {
                grant: opened.call.grant,
                instance: opened.call.instance,
                generation: opened.call.generation,
                invocation: opened.call.invocation,
            },
            command: fetch_boundary_checked::mediation::Command::Return {
                invocation: opened.call.invocation,
                value: vec![fetch_boundary_checked::authority::Atom::Data],
            },
        };
        let (_, obs) = self.step_frame(&frame)?;
        Ok(matches!(
            obs,
            fetch_boundary_checked::mediation::Observation::Returned { .. }
        ))
    }

    fn cancel(&mut self, opened: &OpenedBrokerCall) -> io::Result<bool> {
        if self.disposed {
            return Ok(false);
        }
        let frame = fetch_boundary_checked::mediation::Frame {
            caller: fetch_boundary_checked::authority::Owner::Host,
            command: fetch_boundary_checked::mediation::Command::Cancel {
                invocation: opened.call.invocation,
            },
        };
        let (_, obs) = self.step_frame(&frame)?;
        Ok(matches!(
            obs,
            fetch_boundary_checked::mediation::Observation::Cancelled { .. }
        ))
    }

    fn dispose(&mut self) -> io::Result<()> {
        if self.disposed {
            return Ok(());
        }
        let frame = fetch_boundary_checked::mediation::Frame {
            caller: fetch_boundary_checked::authority::Owner::Host,
            command: fetch_boundary_checked::mediation::Command::Dispose,
        };
        let _ = self.step_frame(&frame)?;
        self.disposed = true;
        Ok(())
    }
}

async fn inject_async_credentials(
    operation: &str,
    binding: &str,
    route: &RouteRule,
    query_req: &mut SsrQueryRequest,
    credential_mode: &AsyncSsrCredentialMode,
    remaining_deadline: Duration,
    allow_in_process_authorized: bool,
) -> Result<(), (&'static str, String)> {
    if route.credential_headers.is_empty() {
        return Ok(());
    }
    match credential_mode {
        AsyncSsrCredentialMode::None => Err((
            "auth_required",
            "route requires host credentials (AsyncSsrCredentialMode::None)".to_owned(),
        )),
        AsyncSsrCredentialMode::InProcessAuthorized => {
            if allow_in_process_authorized {
                Ok(())
            } else {
                Err((
                    "auth_required",
                    "route requires HttpHeaders credential provider".to_owned(),
                ))
            }
        }
        AsyncSsrCredentialMode::HttpHeaders(provider) => {
            let cred_req = SsrCredentialRequest {
                plan_digest: route.plan_digest.clone(),
                operation: operation.to_owned(),
                binding: binding.to_owned(),
                export_id: route.export.clone(),
                origin: route.origin.clone(),
                destination: route.destination.clone(),
                required_headers: route.credential_headers.clone(),
                remaining_deadline,
            };
            let creds = provider
                .acquire_async(&cred_req)
                .await
                .map_err(|err| (err.code(), err.to_string()))?;
            let validated = validate_and_prepare_credential_headers(
                route,
                &creds,
                &query_req.headers,
                &query_req.url,
                query_req.body.as_deref().map_or(0, <[u8]>::len),
                query_req.origin.as_deref(),
                route.destination.as_deref(),
            )?;
            for (k, v) in validated {
                query_req.headers.insert(k, v);
            }
            Ok(())
        }
    }
}

struct AsyncWorkerMediatedFetcher<B: BrokerEngine + Send + 'static, T: AsyncSsrTransport + ?Sized + 'static> {
    effect_id: u32,
    operation: String,
    binding: String,
    route: RouteRule,
    origins: BTreeMap<String, usize>,
    host: Option<SsrHostContext>,
    credential_mode: AsyncSsrCredentialMode,
    resource_admission: SsrResourceAdmission,
    transport: Arc<T>,
    broker: Arc<Mutex<OwnedBrokerSession<B>>>,
    opened: OpenedBrokerCall,
    deadline: Instant,
    cancel: SsrCancellationToken,
    state: Arc<Mutex<crate::stream::MediatedFetchState>>,
}

impl<B: BrokerEngine + Send + 'static, T: AsyncSsrTransport + ?Sized + 'static>
    AsyncSsrMediatedFetcher for AsyncWorkerMediatedFetcher<B, T>
{
    fn fetch_async<'a>(
        &'a self,
        req: SsrMediatedFetchRequest,
    ) -> Pin<Box<dyn Future<Output = Result<SsrHttpResponse, SsrMediatedFetchError>> + Send + 'a>>
    {
        Box::pin(async move {
            if self.cancel.is_cancelled() {
                if let Ok(mut st) = self.state.lock() {
                    st.cancelled = true;
                }
                return Err(SsrMediatedFetchError::Cancelled);
            }
            if self.route.local_only {
                if let Ok(mut st) = self.state.lock() {
                    st.broker_denied = true;
                }
                return Err(SsrMediatedFetchError::Denied(
                    "WASM_BROKER_DENIED: local-only capability has no transport authority"
                        .to_owned(),
                ));
            }
            {
                let mut st = self
                    .state
                    .lock()
                    .map_err(|_| SsrMediatedFetchError::Unavailable("state lock poisoned".to_owned()))?;
                if st.dispatched {
                    st.broker_denied = true;
                    return Err(SsrMediatedFetchError::Denied(
                        "WASM_BROKER_DENIED: unauthorized or replayed fetch".to_owned(),
                    ));
                }
                st.broker_denied = false;
                st.request_budget_denied = false;
            }

            let mut canonical = build_canonical_fetch_request(
                self.effect_id,
                &req,
                &self.route,
                &self.origins,
                self.host.as_ref(),
            )
            .map_err(|err| {
                if let Ok(mut st) = self.state.lock() {
                    st.broker_denied = true;
                }
                SsrMediatedFetchError::Denied(format!("WASM_BROKER_DENIED: {}", err.message))
            })?;

            if let Err(reason) = check_canonical_request_byte_budget(&canonical, &self.route) {
                if let Ok(mut st) = self.state.lock() {
                    st.request_budget_denied = true;
                }
                return Err(SsrMediatedFetchError::Budget(reason));
            }

            let Some(rem) = self
                .deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                if let Ok(mut st) = self.state.lock() {
                    st.cancelled = true;
                }
                return Err(SsrMediatedFetchError::Cancelled);
            };
            let (_, rem_ms) = clamp_remaining_budget(rem, self.route.deadline_ms);
            canonical.query_req.deadline_ms = rem_ms;

            if self.route.credential_headers.is_empty() && self.transport.defers_all_queries() {
                if let Ok(mut st) = self.state.lock() {
                    st.deferred = true;
                }
                return Err(SsrMediatedFetchError::Deferred);
            }

            let issued = {
                let mut b = self
                    .broker
                    .lock()
                    .map_err(|_| SsrMediatedFetchError::Unavailable("broker lock poisoned".to_owned()))?;
                b.issue(&self.opened, canonical.wire_req)
                    .map_err(|e| SsrMediatedFetchError::Denied(e.to_string()))?
            };
            if !issued {
                if let Ok(mut st) = self.state.lock() {
                    st.broker_denied = true;
                }
                return Err(SsrMediatedFetchError::Denied(format!(
                    "WASM_BROKER_DENIED: unauthorized or replayed fetch ({} {})",
                    canonical.query_req.method, canonical.query_req.url
                )));
            }

            let Some(post_rem) = self
                .deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                if let Ok(mut st) = self.state.lock() {
                    st.cancelled = true;
                }
                return Err(SsrMediatedFetchError::Cancelled);
            };
            let (post_dur, post_ms) = clamp_remaining_budget(post_rem, self.route.deadline_ms);
            canonical.query_req.deadline_ms = post_ms;

            if let Err((code, msg)) = inject_async_credentials(
                &self.operation,
                &self.binding,
                &self.route,
                &mut canonical.query_req,
                &self.credential_mode,
                post_dur,
                true,
            )
            .await
            {
                if let Ok(mut st) = self.state.lock() {
                    match code {
                        "auth_required" => st.auth_required_failure = Some(msg.clone()),
                        "budget" => {
                            st.request_budget_denied = true;
                            st.budget_failure = Some(msg.clone());
                        }
                        "cancelled" => st.cancelled = true,
                        "denied" => st.broker_denied = true,
                        _ => {}
                    }
                }
                return Err(match code {
                    "auth_required" => SsrMediatedFetchError::AuthRequired(msg),
                    "budget" => SsrMediatedFetchError::Budget(msg),
                    "cancelled" => SsrMediatedFetchError::Cancelled,
                    "denied" => SsrMediatedFetchError::Denied(msg),
                    _ => SsrMediatedFetchError::Unavailable(msg),
                });
            }

            if self.transport.defers_all_queries() {
                if let Ok(mut st) = self.state.lock() {
                    st.deferred = true;
                }
                return Err(SsrMediatedFetchError::Deferred);
            }

            if let Ok(mut st) = self.state.lock() {
                st.dispatched = true;
            }

            let resp = match self
                .transport
                .execute_http_async(canonical.query_req, self.cancel.clone())
                .await
            {
                SsrHttpOutcome::Response(resp) => resp,
                SsrHttpOutcome::Defer => {
                    if let Ok(mut st) = self.state.lock() {
                        st.deferred = true;
                    }
                    return Err(SsrMediatedFetchError::Deferred);
                }
                SsrHttpOutcome::Error { code, message } => {
                    if let Ok(mut st) = self.state.lock() {
                        match code.as_str() {
                            "auth_required" => st.auth_required_failure = Some(message.clone()),
                            "budget" => st.budget_failure = Some(message.clone()),
                            "denied" => st.broker_denied = true,
                            "cancelled" => st.cancelled = true,
                            _ => {}
                        }
                    }
                    return Err(match code.as_str() {
                        "auth_required" => SsrMediatedFetchError::AuthRequired(message),
                        "budget" => SsrMediatedFetchError::Budget(message),
                        "denied" => SsrMediatedFetchError::Denied(message),
                        "protocol" => SsrMediatedFetchError::Protocol(message),
                        "cancelled" => SsrMediatedFetchError::Cancelled,
                        _ => SsrMediatedFetchError::Unavailable(message),
                    });
                }
            };

            let max_resp_bytes = get_route_response_limit(&self.route);
            let remaining_body_bytes =
                match measure_response_headers(&resp.headers, &self.route, max_resp_bytes) {
                    Ok(rem_b) => rem_b,
                    Err(reason) => {
                        if let Ok(mut st) = self.state.lock() {
                            st.budget_failure = Some(reason.clone());
                        }
                        return Err(SsrMediatedFetchError::Budget(reason));
                    }
                };
            if let Some(rem_bytes) = remaining_body_bytes
                && resp.body.len() > rem_bytes
            {
                let display_max = max_resp_bytes.unwrap_or(rem_bytes);
                let reason = format!(
                    "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                    resp.body.len(),
                    display_max
                );
                if let Ok(mut st) = self.state.lock() {
                    st.budget_failure = Some(reason.clone());
                }
                return Err(SsrMediatedFetchError::Budget(reason));
            }

            if self
                .resource_admission
                .response_exceeds_ssr_limit(resp.body.len())
            {
                if let Ok(mut st) = self.state.lock() {
                    st.deferred = true;
                }
                return Err(SsrMediatedFetchError::Deferred);
            }

            if has_neutral_evaluator(&self.route) {
                let eval_res = evaluate_neutral_response(&self.route, &resp, None, None);
                if let Ok(mut st) = self.state.lock() {
                    if let NeutralEvalResult::ProtocolError { ref reason, .. } = eval_res {
                        st.eval_failure = Some(("protocol".to_owned(), reason.clone()));
                    }
                    st.last_neutral_eval = Some(eval_res);
                }
            }

            Ok(resp)
        })
    }
}

// ============================================================================
// Core Async Streaming SSR Driver
// ============================================================================

enum AsyncQueryWork {
    DirectLegacy {
        query_req: SsrQueryRequest,
        operation: String,
        binding: String,
    },
    DirectNeutral {
        query_req: SsrQueryRequest,
        operation: String,
        binding: String,
    },
    TrustedHost {
        capability: Arc<dyn AsyncSsrTrustedCapability>,
        operation: String,
        binding: String,
        export_id: Option<String>,
        source_digest: Option<String>,
        binding_digest: Option<String>,
        plan_digest: Option<String>,
        actor_name: String,
        arg_json: String,
        route: RouteRule,
    },
    ConfinedWasm {
        factory: Arc<dyn WasmCapabilityFactory>,
        operation: String,
        binding: String,
        arg_json: String,
        route: RouteRule,
    },
}

impl AsyncQueryWork {
    fn route_deadline_ms(&self) -> Option<u32> {
        match self {
            Self::DirectLegacy { query_req, .. } | Self::DirectNeutral { query_req, .. } => {
                query_req.route.deadline_ms
            }
            Self::TrustedHost { route, .. } | Self::ConfinedWasm { route, .. } => route.deadline_ms,
        }
    }

    fn enforces_raw_response_budget(&self) -> bool {
        match self {
            Self::DirectLegacy { .. } => false,
            Self::DirectNeutral { .. } | Self::TrustedHost { .. } | Self::ConfinedWasm { .. } => {
                true
            }
        }
    }
}

struct QueuedAsyncQuery {
    effect_id: u32,
    actor_idx: u32,
    operation: String,
    body_json: String,
    max_response_bytes: Option<usize>,
    opened: OpenedBrokerCall,
    work: AsyncQueryWork,
}

enum AsyncQueryOutcome {
    Outcome(SsrQueryOutcome),
    TimedOut,
    Cancelled,
}

struct ActiveAsyncQuery {
    effect_id: u32,
    actor_idx: u32,
    operation: String,
    body_json: String,
    max_response_bytes: Option<usize>,
    raw_response_budget_enforced: bool,
    deadline: Instant,
    opened: OpenedBrokerCall,
    cancel: SsrCancellationToken,
    _permit: Option<SsrConcurrencyPermit>,
    fut: Pin<Box<dyn Future<Output = AsyncQueryOutcome> + Send>>,
}

#[allow(clippy::too_many_arguments)]
fn build_query_future<B, T>(
    effect_id: u32,
    work: AsyncQueryWork,
    opened: OpenedBrokerCall,
    broker: Arc<Mutex<OwnedBrokerSession<B>>>,
    transport: Arc<T>,
    origins: BTreeMap<String, usize>,
    host: Option<SsrHostContext>,
    credential_mode: AsyncSsrCredentialMode,
    resource_admission: SsrResourceAdmission,
    deadline: Instant,
    deadline_dur: Duration,
    deadline_ms: u64,
    cancel: SsrCancellationToken,
) -> Pin<Box<dyn Future<Output = AsyncQueryOutcome> + Send>>
where
    B: BrokerEngine + Send + 'static,
    T: AsyncSsrTransport + ?Sized + 'static,
{
    match work {
        AsyncQueryWork::DirectLegacy {
            mut query_req,
            operation,
            binding,
        } => Box::pin(async move {
            query_req.deadline_ms = deadline_ms;
            let route = query_req.route.clone();
            if let Err((code, message)) = inject_async_credentials(
                &operation,
                &binding,
                &route,
                &mut query_req,
                &credential_mode,
                deadline_dur,
                false,
            )
            .await
            {
                if code == "cancelled" {
                    return AsyncQueryOutcome::Cancelled;
                }
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: code.to_owned(),
                    message,
                });
            }
            if transport.defers_all_queries() {
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }
            let outcome = transport.execute_query_async(query_req, cancel.clone()).await;
            if cancel.is_cancelled() {
                return AsyncQueryOutcome::Cancelled;
            }
            match &outcome {
                SsrQueryOutcome::OkJson(s)
                    if resource_admission.response_exceeds_ssr_limit(s.len()) =>
                {
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer)
                }
                SsrQueryOutcome::Tagged { raw_json, .. }
                    if resource_admission.response_exceeds_ssr_limit(raw_json.len()) =>
                {
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer)
                }
                _ => AsyncQueryOutcome::Outcome(outcome),
            }
        }),
        AsyncQueryWork::DirectNeutral {
            mut query_req,
            operation,
            binding,
        } => Box::pin(async move {
            query_req.deadline_ms = deadline_ms;
            let route = query_req.route.clone();
            if let Err((code, message)) = inject_async_credentials(
                &operation,
                &binding,
                &route,
                &mut query_req,
                &credential_mode,
                deadline_dur,
                false,
            )
            .await
            {
                if code == "cancelled" {
                    return AsyncQueryOutcome::Cancelled;
                }
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: code.to_owned(),
                    message,
                });
            }
            if transport.defers_all_queries() {
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }
            let resp = match transport.execute_http_async(query_req, cancel.clone()).await {
                SsrHttpOutcome::Response(resp) => resp,
                SsrHttpOutcome::Defer => {
                    return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
                }
                SsrHttpOutcome::Error { code, message } => {
                    if code == "cancelled" || cancel.is_cancelled() {
                        return AsyncQueryOutcome::Cancelled;
                    }
                    return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error { code, message });
                }
            };
            if cancel.is_cancelled() {
                return AsyncQueryOutcome::Cancelled;
            }

            let max_resp_bytes = get_route_response_limit(&route);
            let remaining_body_bytes =
                match measure_response_headers(&resp.headers, &route, max_resp_bytes) {
                    Ok(rem) => rem,
                    Err(reason) => {
                        return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                            code: "budget".to_owned(),
                            message: reason,
                        });
                    }
                };
            if let Some(rem) = remaining_body_bytes
                && resp.body.len() > rem
            {
                let display_max = max_resp_bytes.unwrap_or(rem);
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: "budget".to_owned(),
                    message: format!(
                        "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                        resp.body.len(),
                        display_max
                    ),
                });
            }
            if resource_admission.response_exceeds_ssr_limit(resp.body.len()) {
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }
            if has_neutral_evaluator(&route) {
                return AsyncQueryOutcome::Outcome(resolve_neutral_query_response(&route, resp));
            }
            if (200..300).contains(&resp.status) {
                match String::from_utf8(resp.body) {
                    Ok(text) => AsyncQueryOutcome::Outcome(SsrQueryOutcome::OkJson(text)),
                    Err(_) => AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                        code: "protocol".to_owned(),
                        message: "neutral response body is not valid UTF-8".to_owned(),
                    }),
                }
            } else {
                AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: http_refusal_code(resp.status).to_owned(),
                    message: format!("HTTP {}", resp.status),
                })
            }
        }),
        AsyncQueryWork::TrustedHost {
            capability,
            operation,
            binding,
            export_id,
            source_digest,
            binding_digest,
            plan_digest,
            actor_name,
            arg_json,
            route,
        } => Box::pin(async move {
            if !route.credential_headers.is_empty()
                && matches!(credential_mode, AsyncSsrCredentialMode::None)
            {
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: "auth_required".to_owned(),
                    message: "route requires host credentials (AsyncSsrCredentialMode::None)"
                        .to_owned(),
                });
            }
            let state = Arc::new(Mutex::new(crate::stream::MediatedFetchState::default()));
            let fetcher = Arc::new(AsyncWorkerMediatedFetcher {
                effect_id,
                operation: operation.clone(),
                binding: binding.clone(),
                route: route.clone(),
                origins,
                host: host.clone(),
                credential_mode: credential_mode.clone(),
                resource_admission: resource_admission.clone(),
                transport,
                broker,
                opened,
                deadline,
                cancel: cancel.clone(),
                state: Arc::clone(&state),
            });
            let ctx = AsyncSsrTrustedContext {
                operation,
                binding,
                export_id,
                source_digest,
                binding_digest,
                plan_digest,
                actor_name,
                effect_id,
                arg_json,
                route: route.clone(),
                expected_completions: route.neutral_responses.clone(),
                host_context: host,
                remaining_deadline: deadline_dur,
                cancel: cancel.clone(),
                credential_mode,
                fetcher,
            };
            let raw_outcome = capability.invoke_async(ctx).await;
            if cancel.is_cancelled() {
                return AsyncQueryOutcome::Cancelled;
            }
            let final_state = match state.lock() {
                Ok(mut guard) => std::mem::take(&mut *guard),
                Err(_) => crate::stream::MediatedFetchState::default(),
            };
            match finalize_trusted_host_outcome(&route, final_state, raw_outcome, &resource_admission)
            {
                Some(resolved) => AsyncQueryOutcome::Outcome(resolved),
                None => AsyncQueryOutcome::TimedOut,
            }
        }),
        AsyncQueryWork::ConfinedWasm {
            factory,
            operation,
            binding,
            arg_json,
            route,
        } => Box::pin(async move {
            let raw_inst = match factory.instantiate() {
                Ok(inst) => inst,
                Err(message) => {
                    return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                        code: "unavailable".to_owned(),
                        message,
                    });
                }
            };
            let mut inst = WasmCapGuard::new(raw_inst);
            if inst.abi_version() != 1 {
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: "protocol".to_owned(),
                    message: "WASM capability ABI version mismatch".to_owned(),
                });
            }
            let plan_bytes = factory.plan_json();
            if !plan_bytes.is_empty() {
                let init_rc = inst.init_plan(plan_bytes);
                if init_rc != STATUS_OK {
                    let code = if init_rc == ERR_LIMIT_EXCEEDED {
                        "budget"
                    } else {
                        "protocol"
                    };
                    return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                        code: code.to_owned(),
                        message: format!("cap_init_plan failed (rc={init_rc})"),
                    });
                }
            }
            let Some(op_id) = factory.op_id_for(&operation) else {
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: "protocol".to_owned(),
                    message: format!("WASM capability missing op_id for operation `{operation}`"),
                });
            };
            let arg_bytes = if arg_json.is_empty() {
                b"{}".as_slice()
            } else {
                arg_json.as_bytes()
            };
            let start_rc = inst.start(op_id, arg_bytes);
            let outcome = match start_rc {
                STATUS_COMPLETE_OK => match String::from_utf8(inst.output().to_vec()) {
                    Ok(out_text) => {
                        if resource_admission.response_exceeds_ssr_limit(out_text.len()) {
                            SsrQueryOutcome::Defer
                        } else {
                            SsrQueryOutcome::OkJson(out_text)
                        }
                    }
                    Err(_) => SsrQueryOutcome::Error {
                        code: "protocol".to_owned(),
                        message: "WASM capability output is not valid UTF-8".to_owned(),
                    },
                },
                STATUS_COMPLETE_ERR => match decode_strict_cap_failure(inst.output()) {
                    Ok((code, msg)) => SsrQueryOutcome::Error {
                        code,
                        message: if msg.is_empty() {
                            "wasm capability error".to_owned()
                        } else {
                            msg
                        },
                    },
                    Err(reason) => SsrQueryOutcome::Error {
                        code: "protocol".to_owned(),
                        message: format!("malformed capability failure payload: {reason}"),
                    },
                },
                STATUS_NEED_TRANSPORT => {
                    if route.local_only {
                        return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                            code: "denied".to_owned(),
                            message: format!(
                                "local-only capability {binding} has no transport authority"
                            ),
                        });
                    }
                    let norm_req = match NormalizedCapRequest::from_json_bytes(inst.output()) {
                        Ok(r) => r,
                        Err(err) => {
                            return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                code: err.code.to_owned(),
                                message: err.message,
                            });
                        }
                    };
                    let mut canonical = match build_canonical_cap_request(
                        effect_id,
                        &norm_req,
                        &route,
                        &origins,
                        host.as_ref(),
                    ) {
                        Ok(c) => c,
                        Err(err) => {
                            return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                code: err.code.to_owned(),
                                message: err.message,
                            });
                        }
                    };
                    if let Err(reason) = check_canonical_request_byte_budget(&canonical, &route) {
                        return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                            code: "budget".to_owned(),
                            message: reason,
                        });
                    }
                    if route.credential_headers.is_empty() && transport.defers_all_queries() {
                        return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
                    }
                    let issued = match broker.lock() {
                        Ok(mut b) => b.issue(&opened, canonical.wire_req),
                        Err(_) => {
                            return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                code: "unavailable".to_owned(),
                                message: "broker lock poisoned".to_owned(),
                            });
                        }
                    };
                    match issued {
                        Ok(true) => {}
                        Ok(false) => {
                            return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                code: "denied".to_owned(),
                                message: "broker denied WASM capability request".to_owned(),
                            });
                        }
                        Err(err) => {
                            return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                code: "denied".to_owned(),
                                message: err.to_string(),
                            });
                        }
                    }

                    let Some(post_rem) = deadline
                        .checked_duration_since(Instant::now())
                        .filter(|d| !d.is_zero())
                    else {
                        return AsyncQueryOutcome::TimedOut;
                    };
                    let (post_dur, post_ms) = clamp_remaining_budget(post_rem, route.deadline_ms);
                    canonical.query_req.deadline_ms = post_ms;

                    if let Err((code, message)) = inject_async_credentials(
                        &operation,
                        &binding,
                        &route,
                        &mut canonical.query_req,
                        &credential_mode,
                        post_dur,
                        false,
                    )
                    .await
                    {
                        if code == "cancelled" {
                            return AsyncQueryOutcome::Cancelled;
                        }
                        return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                            code: code.to_owned(),
                            message,
                        });
                    }

                    if transport.defers_all_queries() {
                        return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
                    }

                    let resp = match transport
                        .execute_http_async(canonical.query_req, cancel.clone())
                        .await
                    {
                        SsrHttpOutcome::Response(resp) => resp,
                        SsrHttpOutcome::Defer => {
                            return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
                        }
                        SsrHttpOutcome::Error { code, message } => {
                            if code == "cancelled" || cancel.is_cancelled() {
                                return AsyncQueryOutcome::Cancelled;
                            }
                            return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                code,
                                message,
                            });
                        }
                    };
                    if cancel.is_cancelled() {
                        return AsyncQueryOutcome::Cancelled;
                    }

                    let max_resp_bytes = get_route_response_limit(&route);
                    let remaining_body_bytes =
                        match measure_response_headers(&resp.headers, &route, max_resp_bytes) {
                            Ok(rem_b) => rem_b,
                            Err(reason) => {
                                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                    code: "budget".to_owned(),
                                    message: reason,
                                });
                            }
                        };
                    if let Some(rem_bytes) = remaining_body_bytes
                        && resp.body.len() > rem_bytes
                    {
                        let display_max = max_resp_bytes.unwrap_or(rem_bytes);
                        return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                            code: "budget".to_owned(),
                            message: format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                resp.body.len(),
                                display_max
                            ),
                        });
                    }
                    if resource_admission.response_exceeds_ssr_limit(resp.body.len()) {
                        return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
                    }

                    let neutral_eval = has_neutral_evaluator(&route);
                    let on_resp_rc = inst.on_response_with_headers(
                        u32::from(resp.status),
                        &resp.headers,
                        &resp.body,
                    );
                    match on_resp_rc {
                        STATUS_COMPLETE_OK => {
                            let Ok(out_text) = String::from_utf8(inst.output().to_vec()) else {
                                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                    code: "protocol".to_owned(),
                                    message: "WASM capability response output is not valid UTF-8"
                                        .to_owned(),
                                });
                            };
                            if neutral_eval {
                                match evaluate_neutral_response(
                                    &route,
                                    &resp,
                                    Some("ok"),
                                    Some(&out_text),
                                ) {
                                    NeutralEvalResult::Matched(_)
                                    | NeutralEvalResult::Indeterminate { .. } => {
                                        if serde_json::from_str::<JsonValue>(&out_text).is_err() {
                                            return AsyncQueryOutcome::Outcome(
                                                SsrQueryOutcome::Error {
                                                    code: "protocol".to_owned(),
                                                    message: "WASM capability neutral ok payload is not valid JSON".to_owned(),
                                                },
                                            );
                                        }
                                    }
                                    NeutralEvalResult::ProtocolError { reason, .. } => {
                                        return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                            code: "protocol".to_owned(),
                                            message: reason,
                                        });
                                    }
                                }
                            }
                            SsrQueryOutcome::OkJson(out_text)
                        }
                        STATUS_COMPLETE_ERR => {
                            let Ok((cap_code, cap_msg_raw)) =
                                decode_strict_cap_failure(inst.output())
                            else {
                                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                    code: "protocol".to_owned(),
                                    message: "malformed capability failure payload".to_owned(),
                                });
                            };
                            let cap_message = if cap_msg_raw.is_empty() {
                                format!("HTTP {}", resp.status)
                            } else {
                                cap_msg_raw
                            };
                            if neutral_eval {
                                match evaluate_neutral_response(
                                    &route,
                                    &resp,
                                    Some("failed"),
                                    Some(&cap_code),
                                ) {
                                    NeutralEvalResult::Matched(rule)
                                        if rule.verdict == "applied" =>
                                    {
                                        SsrQueryOutcome::Error {
                                            code: "protocol".to_owned(),
                                            message: "neutral failed completion cannot use applied verdict".to_owned(),
                                        }
                                    }
                                    NeutralEvalResult::Matched(_)
                                    | NeutralEvalResult::Indeterminate { .. } => {
                                        SsrQueryOutcome::Error {
                                            code: cap_code,
                                            message: cap_message,
                                        }
                                    }
                                    NeutralEvalResult::ProtocolError { reason, .. } => {
                                        SsrQueryOutcome::Error {
                                            code: "protocol".to_owned(),
                                            message: reason,
                                        }
                                    }
                                }
                            } else {
                                let code = if !cap_code.is_empty() {
                                    cap_code
                                } else {
                                    http_refusal_code(resp.status).to_owned()
                                };
                                SsrQueryOutcome::Error {
                                    code,
                                    message: cap_message,
                                }
                            }
                        }
                        ERR_LIMIT_EXCEEDED => SsrQueryOutcome::Error {
                            code: "budget".to_owned(),
                            message: format!(
                                "cap_on_response exceeded capability input limit (rc={ERR_LIMIT_EXCEEDED})"
                            ),
                        },
                        other => SsrQueryOutcome::Error {
                            code: "protocol".to_owned(),
                            message: format!("cap_on_response unexpected rc={other}"),
                        },
                    }
                }
                ERR_LIMIT_EXCEEDED => SsrQueryOutcome::Error {
                    code: "budget".to_owned(),
                    message: format!(
                        "cap_start exceeded capability input limit (rc={ERR_LIMIT_EXCEEDED})"
                    ),
                },
                other => SsrQueryOutcome::Error {
                    code: "protocol".to_owned(),
                    message: format!("cap_start unexpected rc={other}"),
                },
            };
            AsyncQueryOutcome::Outcome(outcome)
        }),
    }
}

enum DriverEvent {
    QueryCompleted(usize, AsyncQueryOutcome),
    QueryTimedOut(usize),
    PermitAvailable(SsrConcurrencyPermit),
    RenderDeadlineExpired,
    Cancelled,
    ContextInvalidated,
}

async fn flush_async_update_chunk<O: AsyncSsrOutput + ?Sized>(
    output: &mut O,
    dom_prefix: &str,
    chunks: &[SsrChunk],
    replay_entries: &[ReplayEntry],
    report: &mut SsrStreamReport,
) -> io::Result<usize> {
    if chunks.is_empty() && replay_entries.is_empty() {
        return Ok(0);
    }
    let (out, replay_bytes) = format_update_chunk_string(dom_prefix, chunks, replay_entries)?;
    let out_len = out.len();
    output.write_chunk(out.into_bytes()).await?;
    output.flush().await?;
    report.replay_entries_emitted += replay_entries.len();
    report.update_chunks += 1;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(out_len);
    Ok(replay_bytes)
}

/// Streams a complete progressive HTML5 document asynchronously using an
/// [`SsrBundle`] (preparing per-request isolated actor and broker engines).
pub async fn stream_page_async<O, T>(
    bundle: &SsrBundle,
    req: &AsyncSsrRequest,
    transport: Arc<T>,
    output: &mut O,
) -> io::Result<SsrStreamReport>
where
    O: AsyncSsrOutput + ?Sized,
    T: AsyncSsrTransport + ?Sized + 'static,
{
    let prepared = PreparedBundle::from_bundle(bundle.clone())?;
    stream_page_prepared_async(&prepared, req, transport, output).await
}

/// Streams a complete progressive HTML5 document asynchronously using a
/// pre-validated [`PreparedBundle`] (Sec. 9 & Sec. 12), creating fresh
/// per-request isolated actor, broker, invocation, credential, replay, and
/// cancellation state.
pub async fn stream_page_prepared_async<O, T>(
    prepared: &PreparedBundle,
    req: &AsyncSsrRequest,
    transport: Arc<T>,
    output: &mut O,
) -> io::Result<SsrStreamReport>
where
    O: AsyncSsrOutput + ?Sized,
    T: AsyncSsrTransport + ?Sized + 'static,
{
    stream_page_async_with_engines(
        prepared,
        req,
        InProcessActorEngine::new(),
        InProcessBrokerEngine::new(),
        transport,
        output,
    )
    .await
}

/// Streams a complete progressive HTML5 document asynchronously using explicit
/// [`ActorEngine`] and [`BrokerEngine`] instances.
pub async fn stream_page_async_with_engines<O, A, B, T>(
    prepared: &PreparedBundle,
    req: &AsyncSsrRequest,
    mut actor: A,
    broker: B,
    transport: Arc<T>,
    output: &mut O,
) -> io::Result<SsrStreamReport>
where
    O: AsyncSsrOutput + ?Sized,
    A: ActorEngine + Send,
    B: BrokerEngine + Send + 'static,
    T: AsyncSsrTransport + ?Sized + 'static,
{
    let render_start = Instant::now();
    let bundle = prepared.bundle();
    let base_req = &req.base;

    let cap_flags = actor.capabilities_flags();
    if (cap_flags & CAP_SSR_HTML) == 0 {
        let _ = actor.dispose();
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "actor engine does not advertise CAP_SSR_HTML",
        ));
    }

    if !is_safe_dom_prefix(&base_req.dom_prefix) {
        let _ = actor.dispose();
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid SSR dom_prefix `{}`", base_req.dom_prefix),
        ));
    }

    let resolved_page = base_req
        .page_options
        .resolve(&bundle.manifest.base_path, &bundle.manifest.origins)?;

    if req.cancellation.is_cancelled() {
        let _ = actor.dispose();
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "SSR request cancelled before render start",
        ));
    }
    if let Some(validator) = &base_req.context_validator
        && !validator()
    {
        let _ = actor.dispose();
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "SSR host context invalidated before render start",
        ));
    }

    // 1. Initialize fresh per-request broker session.
    let owned_broker = match OwnedBrokerSession::initialize_from_encoded(
        broker,
        prepared.broker_init_bytes(),
        prepared.broker_check_plan_bytes(),
        bundle.manifest.actor_count,
    ) {
        Ok(sess) => Arc::new(Mutex::new(sess)),
        Err(err) => {
            let _ = actor.dispose();
            return Err(err);
        }
    };

    // 2. Load WIR only when CAP_NEEDS_WIR is set.
    if (cap_flags & CAP_NEEDS_WIR) != 0 {
        let Some(wir) = bundle.wir_bytes.as_deref() else {
            let _ = actor.dispose();
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "actor engine requires app.wir (CAP_NEEDS_WIR) but bundle has no wir bytes",
            ));
        };
        validate_wir_header(wir, bundle.manifest.value_profile)?;
        let rc = actor.load_program(wir);
        if rc < 0 {
            let _ = actor.dispose();
            return Err(io::Error::other(format!(
                "actor_load_program failed with rc={rc}"
            )));
        }
    }

    // 3. Configure per-request DOM prefix and SSR context.
    let prefix_rc = actor.set_dom_prefix(&base_req.dom_prefix);
    if prefix_rc < 0 {
        let _ = actor.dispose();
        return Err(io::Error::other(format!(
            "actor_set_dom_prefix failed with rc={prefix_rc}"
        )));
    }
    let ssr_ctx = build_ssr_context_for_bases(
        &bundle.manifest,
        &resolved_page.application_base,
        &resolved_page.asset_base,
    );
    let ctx_bytes = encode_ssr_context(&ssr_ctx);
    let ctx_rc = actor.set_ssr_context(&ctx_bytes);
    if ctx_rc < 0 {
        let _ = actor.dispose();
        return Err(io::Error::other(format!(
            "actor_set_ssr_context failed with rc={ctx_rc}"
        )));
    }

    // 4. Mount actor in SSR mode.
    let runtime_profile: RuntimeValueProfile = prepared.runtime_profile();
    let (mount_rc, mount_bytes) = actor.mount_ssr();
    if mount_rc != 0 {
        let _ = actor.dispose();
        return Err(io::Error::other(format!(
            "actor_mount_ssr failed with rc={mount_rc}"
        )));
    }
    let mount_frame: SsrResponseFrame =
        decode_ssr_frame_with_profile(&mount_bytes, runtime_profile).map_err(|e| {
            let _ = actor.dispose();
            io::Error::other(format!("decode mount WSRM frame failed with rc={e}"))
        })?;

    let mut report = SsrStreamReport::default();

    // 5. Flush Chunk 1 immediately BEFORE awaiting any query I/O!
    let shell_html = format_shell_chunk(bundle, base_req, &resolved_page, &mount_frame.chunks);
    let shell_len = shell_html.len();
    report.shell_prep_us = render_start
        .elapsed()
        .as_micros()
        .min(u128::from(u64::MAX)) as u64;
    if let Err(err) = output.write_chunk(shell_html.into_bytes()).await {
        let _ = actor.dispose();
        if let Ok(mut b) = owned_broker.lock() {
            let _ = b.dispose();
        }
        return Err(err);
    }
    if let Err(err) = output.flush().await {
        let _ = actor.dispose();
        if let Ok(mut b) = owned_broker.lock() {
            let _ = b.dispose();
        }
        return Err(err);
    }
    report.time_to_first_flush_us = render_start
        .elapsed()
        .as_micros()
        .min(u128::from(u64::MAX)) as u64;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(shell_len);

    // 6. Async event loop driving concurrent queries, backpressure, cancellation, and deadlines.
    let clamped_deadline_ms = base_req.ssr_deadline_ms.min(MAX_SSR_DEADLINE_MS);
    let render_deadline = Instant::now()
        .checked_add(Duration::from_millis(clamped_deadline_ms))
        .unwrap_or_else(Instant::now);

    let max_concurrency = req.max_concurrency.max(1);
    let mut pending_effects: VecDeque<EffectIntent> = mount_frame.effects.into();
    let mut queued_queries: VecDeque<QueuedAsyncQuery> = VecDeque::new();
    let mut active_queries: Vec<ActiveAsyncQuery> = Vec::new();
    let mut seen_effects: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    let mut replay_steps: usize = 0;
    let mut emitted_replay_bytes: usize = 0;
    let mut pending_permit: Option<SsrConcurrencyPermit> = None;
    let mut io_aborted: Option<io::Error> = None;

    let cancel_all = |active: &mut Vec<ActiveAsyncQuery>,
                      queued: &mut VecDeque<QueuedAsyncQuery>,
                      broker_arc: &Arc<Mutex<OwnedBrokerSession<B>>>|
     -> usize {
        let mut count = 0usize;
        for q in active.drain(..) {
            q.cancel.cancel();
            if let Ok(mut b) = broker_arc.lock() {
                let _ = b.cancel(&q.opened);
            }
            count += 1;
        }
        while let Some(q) = queued.pop_front() {
            if let Ok(mut b) = broker_arc.lock() {
                let _ = b.cancel(&q.opened);
            }
            count += 1;
        }
        count
    };

    let context_valid = || {
        base_req
            .context_validator
            .as_ref()
            .is_none_or(|validator| validator())
    };

    loop {
        if req.cancellation.is_cancelled() || !context_valid() {
            report.queries_cancelled +=
                cancel_all(&mut active_queries, &mut queued_queries, &owned_broker);
            break;
        }

        // 6a. Drain newly emitted actor effects.
        let mut sync_chunks: Vec<SsrChunk> = Vec::new();
        let mut sync_replays: Vec<ReplayEntry> = Vec::new();

        while let Some(effect) = pending_effects.pop_front() {
            match effect {
                EffectIntent::Cancel { effect_id } => {
                    if let Some(pos) = active_queries.iter().position(|q| q.effect_id == effect_id)
                    {
                        let q = active_queries.remove(pos);
                        q.cancel.cancel();
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&q.opened);
                        }
                        report.queries_cancelled += 1;
                    }
                    if let Some(pos) = queued_queries.iter().position(|q| q.effect_id == effect_id)
                        && let Some(q) = queued_queries.remove(pos)
                    {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&q.opened);
                        }
                        report.queries_cancelled += 1;
                    }
                }
                EffectIntent::Timer { .. } => {
                    report.timers_deferred += 1;
                }
                EffectIntent::Fetch {
                    effect_id,
                    actor_idx,
                    op_kind,
                    operation,
                    body_json,
                } => {
                    if replay_steps >= MAX_SSR_REPLAY_STEPS_CRATE {
                        break;
                    }
                    if let Some(host_op) = bundle.manifest.host_ops.get(&operation) {
                        if host_op.adapter == "history_watch" {
                            if op_kind == OP_MUTATION {
                                report.mutations_deferred += 1;
                                continue;
                            }
                            if !is_actor_host_op_authorized(bundle, actor_idx, &operation) {
                                report.queries_denied += 1;
                                continue;
                            }
                            let cfg = host_op
                                .configuration
                                .clone()
                                .unwrap_or_else(|| serde_json::json!({}));
                            let route_val = parse_route_url(
                                &resolved_page.application_base,
                                &cfg,
                                &base_req.path,
                                &base_req.query,
                            );
                            let payload_str = route_val.to_string();
                            let encoded = encode_deliver_response(effect_id, &payload_str);
                            let (rc, out) = actor.deliver_response(&encoded);
                            if rc == 0 {
                                let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode host-op WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                replay_steps += 1;
                                report.host_ops_fulfilled += 1;
                                sync_chunks.extend(frame.chunks);
                                sync_replays.push(ReplayEntry {
                                    effect_id,
                                    actor: actor_idx,
                                    op: operation,
                                    body: body_json,
                                    kind: "ok",
                                    variant: None,
                                    payload: Some(payload_str),
                                    code: None,
                                    message: None,
                                });
                                pending_effects.extend(frame.effects);
                            }
                            continue;
                        }
                        if host_op.adapter == "session_info" {
                            if op_kind == OP_MUTATION {
                                report.mutations_deferred += 1;
                                continue;
                            }
                            if op_kind != OP_QUERY
                                || !is_actor_host_op_authorized(bundle, actor_idx, &operation)
                            {
                                report.queries_denied += 1;
                                continue;
                            }
                            let viewer = base_req
                                .host
                                .as_ref()
                                .and_then(|h| h.viewer_json.clone())
                                .or_else(|| transport.current_viewer());
                            if let Some(viewer_json) = viewer {
                                let encoded = encode_deliver_response(effect_id, &viewer_json);
                                let (rc, out) = actor.deliver_response(&encoded);
                                if rc == 0 {
                                    let frame = decode_ssr_frame_with_profile(
                                        &out,
                                        runtime_profile,
                                    )
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode viewer WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                    replay_steps += 1;
                                    report.host_ops_fulfilled += 1;
                                    sync_chunks.extend(frame.chunks);
                                    sync_replays.push(ReplayEntry {
                                        effect_id,
                                        actor: actor_idx,
                                        op: operation,
                                        body: body_json,
                                        kind: "ok",
                                        variant: None,
                                        payload: Some(viewer_json),
                                        code: None,
                                        message: None,
                                    });
                                    pending_effects.extend(frame.effects);
                                }
                            } else {
                                report.host_ops_deferred += 1;
                            }
                            continue;
                        }
                        if is_ssr_deferred_host_adapter(&host_op.adapter) {
                            report.host_ops_deferred += 1;
                            continue;
                        }
                    }

                    // Host-configured read-only viewer operations
                    let is_host_viewer_op = base_req
                        .host
                        .as_ref()
                        .is_some_and(|h| h.viewer_operations.contains(&operation));
                    if is_host_viewer_op && op_kind == OP_QUERY {
                        let actor_id = (actor_idx as usize).saturating_add(1);
                        let authorized_query_route = find_actor_grant(bundle, actor_id, &operation)
                            .and_then(|(grant, _, _, route_slot)| {
                                let route = bundle.manifest.routes.get(route_slot)?;
                                let valid = route_slot == grant.plan
                                    && route.slot == route_slot
                                    && grant.kind == 0
                                    && grant.actor == actor_id
                                    && route.kind != "mutation"
                                    && route.kind != "stream";
                                if !valid {
                                    return None;
                                }
                                if matches!(
                                    find_approved_trust(&bundle.manifest, route, &operation),
                                    Some("confined_adapter")
                                ) {
                                    return None;
                                }
                                Some(route)
                            });
                        if authorized_query_route.is_some() {
                            let viewer = base_req
                                .host
                                .as_ref()
                                .and_then(|h| h.viewer_json.clone())
                                .or_else(|| transport.current_viewer());
                            if let Some(viewer_json) = viewer {
                                let encoded = encode_deliver_response(effect_id, &viewer_json);
                                let (rc, out) = actor.deliver_response(&encoded);
                                if rc == 0 {
                                    let frame = decode_ssr_frame_with_profile(
                                        &out,
                                        runtime_profile,
                                    )
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode viewer WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                    replay_steps += 1;
                                    report.host_ops_fulfilled += 1;
                                    sync_chunks.extend(frame.chunks);
                                    sync_replays.push(ReplayEntry {
                                        effect_id,
                                        actor: actor_idx,
                                        op: operation,
                                        body: body_json,
                                        kind: "ok",
                                        variant: None,
                                        payload: Some(viewer_json),
                                        code: None,
                                        message: None,
                                    });
                                    pending_effects.extend(frame.effects);
                                }
                                continue;
                            }
                        }
                    }

                    // Strict read-only classification
                    if op_kind == OP_MUTATION {
                        report.mutations_deferred += 1;
                        continue;
                    }
                    if op_kind == OP_STREAM {
                        report.streams_deferred += 1;
                        continue;
                    }
                    if op_kind != OP_QUERY {
                        report.queries_denied += 1;
                        continue;
                    }
                    if !seen_effects.insert(effect_id) {
                        report.queries_denied += 1;
                        continue;
                    }

                    let actor_id = (actor_idx as usize).saturating_add(1);
                    let Some((grant, declared_slot, approved_slot, route_slot)) =
                        find_actor_grant(bundle, actor_id, &operation)
                    else {
                        report.queries_denied += 1;
                        continue;
                    };
                    let Some(route) = bundle.manifest.routes.get(route_slot) else {
                        report.queries_denied += 1;
                        continue;
                    };
                    if route.kind == "mutation" {
                        report.mutations_deferred += 1;
                        continue;
                    }
                    if route.kind == "stream" {
                        report.streams_deferred += 1;
                        continue;
                    }
                    if route.kind != "query"
                        || route_slot != grant.plan
                        || route.slot != route_slot
                        || grant.kind != 0
                    {
                        report.queries_denied += 1;
                        continue;
                    }

                    let approved_cap = find_approved_cap(&bundle.manifest, route, &operation);
                    let approved_trust = approved_cap.map(|c| c.trust.as_str());
                    match approved_trust {
                        Some("direct_broker" | "trusted_host" | "confined_wasm") | None => {}
                        Some(_) => {
                            report.queries_denied += 1;
                            continue;
                        }
                    }

                    if route.ndjson || route.stream_limits.is_some() {
                        report.queries_deferred += 1;
                        continue;
                    }

                    let binding_opt =
                        resolve_binding_name(&bundle.manifest, route, approved_cap, &operation);
                    let binding_name = binding_opt.unwrap_or(operation.as_str()).to_owned();

                    let admission_req = SsrResourceAdmissionRequest {
                        operation: operation.clone(),
                        binding: binding_name.clone(),
                        route_response_bytes: route_response_limit(route),
                        current_replay_bytes: emitted_replay_bytes,
                        active_queries: active_queries.len() + queued_queries.len(),
                    };
                    if !base_req.resource_admission.admits_operation(&admission_req) {
                        report.queries_deferred += 1;
                        continue;
                    }

                    if Instant::now() >= render_deadline {
                        report.queries_timed_out += 1;
                        continue;
                    }
                    if active_queries.len() + queued_queries.len() >= MAX_SSR_REPLAY_STEPS_CRATE {
                        report.queries_deferred += 1;
                        continue;
                    }

                    match approved_trust {
                        Some("trusted_host") => {
                            let cap_opt: Option<Arc<dyn AsyncSsrTrustedCapability>> = req
                                .async_capabilities
                                .as_ref()
                                .and_then(|reg| {
                                    reg.lookup_trusted_for_contract(approved_cap, route, &operation)
                                })
                                .or_else(|| {
                                    base_req.capabilities.as_ref().and_then(|reg| {
                                        reg.lookup_trusted_for_contract(
                                            approved_cap,
                                            route,
                                            &operation,
                                        )
                                        .map(|sync_cap| {
                                            Arc::new(SyncTrustedCapabilityAdapter {
                                                inner: sync_cap,
                                            })
                                                as Arc<dyn AsyncSsrTrustedCapability>
                                        })
                                    })
                                });
                            let Some(capability) = cap_opt else {
                                report.queries_deferred += 1;
                                continue;
                            };
                            let opened = match owned_broker.lock() {
                                Ok(mut b) => b.open_call(
                                    actor_id,
                                    grant,
                                    declared_slot,
                                    approved_slot,
                                )?,
                                Err(_) => None,
                            };
                            let Some(opened) = opened else {
                                report.queries_denied += 1;
                                continue;
                            };
                            let actor_name =
                                resolve_actor_name(bundle, actor_idx, &operation, approved_cap);
                            queued_queries.push_back(QueuedAsyncQuery {
                                effect_id,
                                actor_idx,
                                operation: operation.clone(),
                                body_json: body_json.clone(),
                                max_response_bytes: route_response_limit(route),
                                opened,
                                work: AsyncQueryWork::TrustedHost {
                                    capability,
                                    operation,
                                    binding: binding_name,
                                    export_id: route.export.clone(),
                                    source_digest: approved_cap
                                        .and_then(|c| c.source_digest.clone()),
                                    binding_digest: approved_cap
                                        .and_then(|c| c.binding_digest.clone()),
                                    plan_digest: route.plan_digest.clone(),
                                    actor_name,
                                    arg_json: body_json,
                                    route: route.clone(),
                                },
                            });
                        }
                        Some("confined_wasm") => {
                            let factory_opt = req
                                .async_capabilities
                                .as_ref()
                                .and_then(|reg| reg.lookup_wasm(binding_opt, &operation))
                                .or_else(|| {
                                    base_req
                                        .capabilities
                                        .as_ref()
                                        .and_then(|reg| reg.lookup_wasm(binding_opt, &operation))
                                });
                            let Some(factory) = factory_opt else {
                                report.queries_deferred += 1;
                                continue;
                            };
                            let Some(cap_entry) = approved_cap else {
                                report.queries_denied += 1;
                                continue;
                            };
                            if validate_wasm_cap_pins(cap_entry, factory.as_ref()).is_err() {
                                report.queries_denied += 1;
                                continue;
                            }
                            let opened = match owned_broker.lock() {
                                Ok(mut b) => b.open_call(
                                    actor_id,
                                    grant,
                                    declared_slot,
                                    approved_slot,
                                )?,
                                Err(_) => None,
                            };
                            let Some(opened) = opened else {
                                report.queries_denied += 1;
                                continue;
                            };
                            queued_queries.push_back(QueuedAsyncQuery {
                                effect_id,
                                actor_idx,
                                operation: operation.clone(),
                                body_json: body_json.clone(),
                                max_response_bytes: route_response_limit(route),
                                opened,
                                work: AsyncQueryWork::ConfinedWasm {
                                    factory,
                                    operation,
                                    binding: binding_name,
                                    arg_json: body_json,
                                    route: route.clone(),
                                },
                            });
                        }
                        Some("direct_broker") | None => {
                            if route.local_only {
                                report.queries_deferred += 1;
                                continue;
                            }
                            if route.credential_headers.is_empty()
                                && transport.defers_all_queries()
                            {
                                report.queries_deferred += 1;
                                continue;
                            }
                            let opened = match owned_broker.lock() {
                                Ok(mut b) => b.open_call(
                                    actor_id,
                                    grant,
                                    declared_slot,
                                    approved_slot,
                                )?,
                                Err(_) => None,
                            };
                            let Some(opened) = opened else {
                                report.queries_denied += 1;
                                continue;
                            };
                            let built = match build_canonical_query_request(
                                effect_id,
                                &body_json,
                                route,
                                &bundle.manifest.origins,
                                base_req.host.as_ref(),
                            ) {
                                Ok(b) => b,
                                Err(_) => {
                                    if let Ok(mut b) = owned_broker.lock() {
                                        let _ = b.cancel(&opened);
                                    }
                                    report.queries_denied += 1;
                                    continue;
                                }
                            };
                            let issued = match owned_broker.lock() {
                                Ok(mut b) => b.issue(&opened, built.wire_req)?,
                                Err(_) => false,
                            };
                            if !issued {
                                if let Ok(mut b) = owned_broker.lock() {
                                    let _ = b.cancel(&opened);
                                }
                                report.queries_denied += 1;
                                continue;
                            }
                            let work = if route.transport.as_deref() == Some("neutral") {
                                AsyncQueryWork::DirectNeutral {
                                    query_req: built.query_req,
                                    operation: operation.clone(),
                                    binding: binding_name,
                                }
                            } else {
                                AsyncQueryWork::DirectLegacy {
                                    query_req: built.query_req,
                                    operation: operation.clone(),
                                    binding: binding_name,
                                }
                            };
                            queued_queries.push_back(QueuedAsyncQuery {
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                max_response_bytes: route_response_limit(route),
                                opened,
                                work,
                            });
                        }
                        Some(_) => unreachable!(),
                    }
                }
            }
        }

        // Flush synchronous host-op chunks immediately.
        if !sync_chunks.is_empty() || !sync_replays.is_empty() {
            match flush_async_update_chunk(
                output,
                &base_req.dom_prefix,
                &sync_chunks,
                &sync_replays,
                &mut report,
            )
            .await
            {
                Ok(rbytes) => {
                    emitted_replay_bytes = emitted_replay_bytes.saturating_add(rbytes);
                }
                Err(err) => {
                    report.queries_cancelled +=
                        cancel_all(&mut active_queries, &mut queued_queries, &owned_broker);
                    io_aborted = Some(err);
                    break;
                }
            }
        }

        if replay_steps >= MAX_SSR_REPLAY_STEPS_CRATE {
            report.queries_cancelled +=
                cancel_all(&mut active_queries, &mut queued_queries, &owned_broker);
            break;
        }

        // 6b. Launch queued queries up to per-render and process-wide concurrency limits.
        while active_queries.len() < max_concurrency {
            let Some(q) = queued_queries.pop_front() else {
                break;
            };
            let Some(rem) = render_deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                if let Ok(mut b) = owned_broker.lock() {
                    let _ = b.cancel(&q.opened);
                }
                report.queries_timed_out += 1;
                continue;
            };

            let permit = if let Some(p) = pending_permit.take() {
                Some(p)
            } else if let Some(limiter) = &req.global_limiter {
                match limiter.try_acquire() {
                    Some(p) => Some(p),
                    None => {
                        queued_queries.push_front(q);
                        break;
                    }
                }
            } else {
                None
            };

            let (worker_dur, worker_ms) = clamp_remaining_budget(rem, q.work.route_deadline_ms());
            let worker_deadline = Instant::now()
                .checked_add(worker_dur)
                .map_or(render_deadline, |d| d.min(render_deadline));
            let raw_response_budget_enforced = q.work.enforces_raw_response_budget();
            let query_cancel = SsrCancellationToken::new();
            let fut = build_query_future(
                q.effect_id,
                q.work,
                q.opened.clone(),
                Arc::clone(&owned_broker),
                Arc::clone(&transport),
                bundle.manifest.origins.clone(),
                base_req.host.clone(),
                req.credential_mode.clone(),
                base_req.resource_admission.clone(),
                worker_deadline,
                worker_dur,
                worker_ms,
                query_cancel.clone(),
            );
            active_queries.push(ActiveAsyncQuery {
                effect_id: q.effect_id,
                actor_idx: q.actor_idx,
                operation: q.operation,
                body_json: q.body_json,
                max_response_bytes: q.max_response_bytes,
                raw_response_budget_enforced,
                deadline: worker_deadline,
                opened: q.opened,
                cancel: query_cancel,
                _permit: permit,
                fut,
            });
            report.queries_dispatched += 1;
            report.max_observed_concurrency =
                report.max_observed_concurrency.max(active_queries.len());
        }

        if active_queries.is_empty() && queued_queries.is_empty() {
            break;
        }

        // 6c. Poll all active query futures concurrently + global permit waiter + deadlines + cancellation.
        let need_global_permit = active_queries.len() < max_concurrency
            && !queued_queries.is_empty()
            && pending_permit.is_none()
            && req.global_limiter.is_some();
        let mut permit_fut = need_global_permit
            .then(|| {
                req.global_limiter
                    .as_ref()
                    .map(|l| l.acquire_async(req.cancellation.clone()))
            })
            .flatten();

        let event = poll_fn(|cx| {
            if req.cancellation.is_cancelled() {
                return Poll::Ready(DriverEvent::Cancelled);
            }
            if !context_valid() {
                return Poll::Ready(DriverEvent::ContextInvalidated);
            }
            let now = Instant::now();
            if now >= render_deadline {
                return Poll::Ready(DriverEvent::RenderDeadlineExpired);
            }

            // Check per-query deadlines first.
            let mut nearest_deadline = render_deadline;
            for (idx, q) in active_queries.iter().enumerate() {
                if now >= q.deadline {
                    return Poll::Ready(DriverEvent::QueryTimedOut(idx));
                }
                if q.deadline < nearest_deadline {
                    nearest_deadline = q.deadline;
                }
            }

            // Poll every active query future so all in-flight queries progress concurrently!
            for (idx, q) in active_queries.iter_mut().enumerate() {
                if let Poll::Ready(outcome) = q.fut.as_mut().poll(cx) {
                    return Poll::Ready(DriverEvent::QueryCompleted(idx, outcome));
                }
            }

            // Poll global concurrency permit if we have queued queries waiting for a slot.
            if let Some(pf) = permit_fut.as_mut()
                && let Poll::Ready(maybe_permit) = Pin::new(pf).poll(cx)
            {
                return match maybe_permit {
                    Some(permit) => Poll::Ready(DriverEvent::PermitAvailable(permit)),
                    None => Poll::Ready(DriverEvent::Cancelled),
                };
            }

            // Register wakeups for cancellation and the nearest deadline.
            req.cancellation.register_waker(cx.waker());
            schedule_deadline_wake(nearest_deadline, cx.waker());
            Poll::Pending
        })
        .await;

        match event {
            DriverEvent::PermitAvailable(permit) => {
                pending_permit = Some(permit);
                continue;
            }
            DriverEvent::Cancelled | DriverEvent::ContextInvalidated => {
                report.queries_cancelled +=
                    cancel_all(&mut active_queries, &mut queued_queries, &owned_broker);
                break;
            }
            DriverEvent::RenderDeadlineExpired => {
                report.queries_timed_out +=
                    cancel_all(&mut active_queries, &mut queued_queries, &owned_broker);
                break;
            }
            DriverEvent::QueryTimedOut(idx) => {
                let entry = active_queries.remove(idx);
                entry.cancel.cancel();
                if let Ok(mut b) = owned_broker.lock() {
                    let _ = b.cancel(&entry.opened);
                }
                report.queries_timed_out += 1;
            }
            DriverEvent::QueryCompleted(idx, outcome) => {
                let entry = active_queries.remove(idx);
                let effect_id = entry.effect_id;
                match outcome {
                    AsyncQueryOutcome::TimedOut => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&entry.opened);
                        }
                        report.queries_timed_out += 1;
                    }
                    AsyncQueryOutcome::Cancelled => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&entry.opened);
                        }
                        report.queries_cancelled += 1;
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer) => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&entry.opened);
                        }
                        report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                        report.queries_deferred += 1;
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::OkJson(json_payload)) => {
                        if !entry.raw_response_budget_enforced
                            && let Some(limit) = entry.max_response_bytes
                            && json_payload.len() > limit
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&entry.opened);
                            }
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                json_payload.len(),
                                limit
                            );
                            let err_bytes = encode_deliver_error(effect_id, "budget", &err_msg);
                            let (erc, eout) = actor.deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode budget-error WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let replay = ReplayEntry {
                                    effect_id,
                                    actor: entry.actor_idx,
                                    op: entry.operation,
                                    body: entry.body_json,
                                    kind: "error",
                                    variant: None,
                                    payload: None,
                                    code: Some("budget".to_owned()),
                                    message: Some(err_msg),
                                };
                                match flush_async_update_chunk(
                                    output,
                                    &base_req.dom_prefix,
                                    &frame.chunks,
                                    &[replay],
                                    &mut report,
                                )
                                .await
                                {
                                    Ok(rb) => {
                                        emitted_replay_bytes =
                                            emitted_replay_bytes.saturating_add(rb);
                                    }
                                    Err(err) => {
                                        report.queries_cancelled += cancel_all(
                                            &mut active_queries,
                                            &mut queued_queries,
                                            &owned_broker,
                                        );
                                        io_aborted = Some(err);
                                        break;
                                    }
                                }
                                pending_effects.extend(frame.effects);
                            } else {
                                report.queries_failed += 1;
                            }
                            continue;
                        }
                        if base_req
                            .resource_admission
                            .response_exceeds_ssr_limit(json_payload.len())
                            || base_req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, json_payload.len())
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&entry.opened);
                            }
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        let returned = match owned_broker.lock() {
                            Ok(mut b) => b.complete_return(&entry.opened)?,
                            Err(_) => false,
                        };
                        if !returned {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&entry.opened);
                            }
                            report.queries_denied += 1;
                            continue;
                        }
                        let encoded = encode_deliver_response(effect_id, &json_payload);
                        let (rc, out) = actor.deliver_response(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            let replay = ReplayEntry {
                                effect_id,
                                actor: entry.actor_idx,
                                op: entry.operation,
                                body: entry.body_json,
                                kind: "ok",
                                variant: None,
                                payload: Some(json_payload),
                                code: None,
                                message: None,
                            };
                            match flush_async_update_chunk(
                                output,
                                &base_req.dom_prefix,
                                &frame.chunks,
                                &[replay],
                                &mut report,
                            )
                            .await
                            {
                                Ok(rb) => {
                                    emitted_replay_bytes = emitted_replay_bytes.saturating_add(rb);
                                }
                                Err(err) => {
                                    report.queries_cancelled += cancel_all(
                                        &mut active_queries,
                                        &mut queued_queries,
                                        &owned_broker,
                                    );
                                    io_aborted = Some(err);
                                    break;
                                }
                            }
                            pending_effects.extend(frame.effects);
                        } else if rc != ERR_RUNTIME {
                            let err_msg = format!("actor_deliver_response failed (rc={rc})");
                            let err_bytes = encode_deliver_error(effect_id, "protocol", &err_msg);
                            let (erc, eout) = actor.deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode protocol-error WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let replay = ReplayEntry {
                                    effect_id,
                                    actor: entry.actor_idx,
                                    op: entry.operation,
                                    body: entry.body_json,
                                    kind: "error",
                                    variant: None,
                                    payload: None,
                                    code: Some("protocol".to_owned()),
                                    message: Some(err_msg),
                                };
                                match flush_async_update_chunk(
                                    output,
                                    &base_req.dom_prefix,
                                    &frame.chunks,
                                    &[replay],
                                    &mut report,
                                )
                                .await
                                {
                                    Ok(rb) => {
                                        emitted_replay_bytes =
                                            emitted_replay_bytes.saturating_add(rb);
                                    }
                                    Err(err) => {
                                        report.queries_cancelled += cancel_all(
                                            &mut active_queries,
                                            &mut queued_queries,
                                            &owned_broker,
                                        );
                                        io_aborted = Some(err);
                                        break;
                                    }
                                }
                                pending_effects.extend(frame.effects);
                            } else {
                                report.queries_failed += 1;
                            }
                        } else {
                            report.queries_failed += 1;
                        }
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Tagged { variant, raw_json }) => {
                        if base_req
                            .resource_admission
                            .response_exceeds_ssr_limit(raw_json.len())
                            || base_req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, raw_json.len())
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&entry.opened);
                            }
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        let returned = match owned_broker.lock() {
                            Ok(mut b) => b.complete_return(&entry.opened)?,
                            Err(_) => false,
                        };
                        if !returned {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&entry.opened);
                            }
                            report.queries_denied += 1;
                            continue;
                        }
                        let encoded =
                            encode_deliver_tagged_response(effect_id, &variant, &raw_json);
                        let (rc, out) = actor.deliver_tagged_response(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode tagged-delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            let replay = ReplayEntry {
                                effect_id,
                                actor: entry.actor_idx,
                                op: entry.operation,
                                body: entry.body_json,
                                kind: "tagged",
                                variant: Some(variant),
                                payload: Some(raw_json),
                                code: None,
                                message: None,
                            };
                            match flush_async_update_chunk(
                                output,
                                &base_req.dom_prefix,
                                &frame.chunks,
                                &[replay],
                                &mut report,
                            )
                            .await
                            {
                                Ok(rb) => {
                                    emitted_replay_bytes = emitted_replay_bytes.saturating_add(rb);
                                }
                                Err(err) => {
                                    report.queries_cancelled += cancel_all(
                                        &mut active_queries,
                                        &mut queued_queries,
                                        &owned_broker,
                                    );
                                    io_aborted = Some(err);
                                    break;
                                }
                            }
                            pending_effects.extend(frame.effects);
                        } else {
                            report.queries_failed += 1;
                        }
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error { code, message }) => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&entry.opened);
                        }
                        let encoded = encode_deliver_error(effect_id, &code, &message);
                        let (rc, out) = actor.deliver_error(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode error-delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            report.queries_failed += 1;
                            let replay = ReplayEntry {
                                effect_id,
                                actor: entry.actor_idx,
                                op: entry.operation,
                                body: entry.body_json,
                                kind: "error",
                                variant: None,
                                payload: None,
                                code: Some(code),
                                message: Some(message),
                            };
                            match flush_async_update_chunk(
                                output,
                                &base_req.dom_prefix,
                                &frame.chunks,
                                &[replay],
                                &mut report,
                            )
                            .await
                            {
                                Ok(rb) => {
                                    emitted_replay_bytes = emitted_replay_bytes.saturating_add(rb);
                                }
                                Err(err) => {
                                    report.queries_cancelled += cancel_all(
                                        &mut active_queries,
                                        &mut queued_queries,
                                        &owned_broker,
                                    );
                                    io_aborted = Some(err);
                                    break;
                                }
                            }
                            pending_effects.extend(frame.effects);
                        } else {
                            report.queries_failed += 1;
                        }
                    }
                }
            }
        }
    }

    // 7. Dispose actor & broker cleanly; flush final closing chunk if output did not fail.
    if let Some(err) = io_aborted {
        let _ = actor.dispose();
        if let Ok(mut b) = owned_broker.lock() {
            let _ = b.dispose();
        }
        return Err(err);
    }

    let final_html = format_final_chunk(bundle, &resolved_page);
    let final_len = final_html.len();
    output.write_chunk(final_html.into_bytes()).await?;
    output.flush().await?;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(final_len);

    let _ = actor.dispose();
    if let Ok(mut b) = owned_broker.lock() {
        let _ = b.dispose();
    }
    report.total_render_us = render_start
        .elapsed()
        .as_micros()
        .min(u128::from(u64::MAX)) as u64;
    Ok(report)
}
