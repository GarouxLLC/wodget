//! Executor-agnostic asynchronous embedded streaming SSR (`stream_page_async`
//! and `stream_page_prepared_async`).
//!
//! Zero mandatory async-runtime or web-framework dependencies: built exclusively
//! on `std::future::Future`, `std::pin::Pin`, and `std::task` so any async
//! runtime, HTTP server framework, or minimal single-threaded test executor can
//! `.await` it natively.
//!
//! Enforces every SSR security and determinism invariant:
//! - Fresh per-request isolated actor and broker state.
//! - Immediate Chunk 1 HTML shell flush before awaiting queries.
//! - Concurrent polling of active queries with per-render and process-wide
//!   non-blocking [`SsrConcurrencyLimiter`] permits.
//! - Bounded output backpressure via [`AsyncSsrOutput`],
//!   [`bounded_chunk_channel`], and [`BoundedChunkSender`].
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
        AsyncSsrCredentialMode, AsyncSsrCredentialProvider, SsrCredentialModeKind,
        SsrCredentialRequest, SsrHostContext, SsrPageOptions, SsrResourceAdmission,
        SsrResourceAdmissionRequest, prevalidate_credential_route,
        validate_and_prepare_credential_headers,
    },
    stream::{
        BrokerRelayOps, EffectDisposition, MAX_ACTOR_REPLAY_STEPS_CRATE, MAX_SSR_DEADLINE_MS,
        MAX_SSR_REPLAY_STEPS_CRATE, OpenedBrokerCall, OptionBActorPool, PoppedPendingEffect,
        PreparedBundle, ReplayAccountingMode, ReplayEntry, SsrBundle, SsrRequest, SsrStreamReport,
        admit_error_replay, admit_per_actor_error_replay, base_per_actor_replay_framing_bytes,
        build_canonical_query_request, build_ssr_context_for_bases, clamp_remaining_budget,
        classify_wire_op_kind, deliver_denied_effect, deliver_error_effect,
        finalize_trusted_host_outcome, find_actor_grant, find_approved_cap, find_approved_trust,
        format_final_chunk, format_per_actor_replay_scripts_with_observer, format_shell_chunk,
        format_swap_only_chunk_string, format_update_chunk_string, is_actor_host_op_authorized,
        is_non_deferrable_error_code, is_option_b_per_actor, is_safe_dom_prefix,
        is_ssr_deferred_host_adapter, parse_route_url, resolve_actor_name, resolve_binding_name,
        resolve_page_csp, route_response_limit, serialized_option_a_replay_script_bytes,
        transition_effect_disposition, transition_effect_disposition_for,
        validate_actor_chunks_attribution, validate_wir_header,
    },
    transport::{
        SsrHttpOutcome, SsrHttpRequest, SsrHttpResponse, SsrQueryOutcome, SsrQueryRequest,
        SsrTransport, http_refusal_code,
    },
};
use actor_broker_checked::ssr_mediation::{
    SsrEffectDecision, SsrOpKind, classify_ssr_effect as verified_classify_ssr_effect,
};
use actor_wasm_runtime::{
    ir_bin::{
        CAP_NEEDS_WIR, CAP_SSR_HTML, ERR_RUNTIME, EffectIntent, OP_QUERY, OP_STREAM, SsrChunk,
        SsrResponseFrame, decode_ssr_frame_with_profile,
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
use wodget::wasm::{
    ActorIsolationMode, CapabilityBindingEntry, NeutralResponseRule, RouteRule, WasmManifest,
};

const DEFAULT_MAX_ASYNC_CONCURRENCY: usize = 16;

// ============================================================================
// Executor-Agnostic Process-Wide Deadline Waker
// ============================================================================

struct TimerEntry {
    deadline: Instant,
    slot_id: u64,
    generation: u64,
}

impl PartialEq for TimerEntry {
    fn eq(&self, other: &Self) -> bool {
        self.deadline == other.deadline
            && self.slot_id == other.slot_id
            && self.generation == other.generation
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
            .then_with(|| self.slot_id.cmp(&other.slot_id))
            .then_with(|| self.generation.cmp(&other.generation))
    }
}

struct TimerWheelState {
    heap: BinaryHeap<Reverse<TimerEntry>>,
    active_slots: BTreeMap<u64, (Instant, u64, Waker)>,
}

struct TimerWheel {
    state: Mutex<TimerWheelState>,
    cv: Condvar,
    next_slot_id: AtomicU64,
    next_generation: AtomicU64,
    thread_started: AtomicBool,
}

fn prune_stale_heap_entries(state: &mut TimerWheelState) {
    let threshold = state
        .active_slots
        .len()
        .saturating_mul(2)
        .saturating_add(64);
    if state.heap.len() > threshold {
        let active = &state.active_slots;
        state.heap.retain(|Reverse(entry)| {
            active
                .get(&entry.slot_id)
                .is_some_and(|(_, active_gen, _)| *active_gen == entry.generation)
        });
    }
}

fn ensure_timer_thread_running(wheel: &'static TimerWheel) -> bool {
    if wheel.thread_started.load(Ordering::Acquire) {
        return true;
    }
    let _spawn_guard = match wheel.state.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    if wheel.thread_started.load(Ordering::Acquire) {
        return true;
    }
    let spawned = thread::Builder::new()
        .name("wodget-ssr-timer".to_owned())
        .spawn(move || {
            let w = global_timer_wheel();
            let mut guard = match w.state.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            loop {
                let now = Instant::now();
                let mut due = Vec::new();
                while let Some(Reverse(top)) = guard.heap.peek() {
                    if top.deadline <= now {
                        if let Some(Reverse(entry)) = guard.heap.pop()
                            && guard
                                .active_slots
                                .get(&entry.slot_id)
                                .is_some_and(|(_, active_gen, _)| *active_gen == entry.generation)
                            && let Some((_, _, waker)) = guard.active_slots.remove(&entry.slot_id)
                        {
                            due.push(waker);
                        }
                    } else {
                        // Discard superseded/cancelled entries sitting at the top of the heap.
                        let is_active = guard
                            .active_slots
                            .get(&top.slot_id)
                            .is_some_and(|(_, active_gen, _)| *active_gen == top.generation);
                        if !is_active {
                            let _ = guard.heap.pop();
                            continue;
                        }
                        break;
                    }
                }
                prune_stale_heap_entries(&mut guard);
                if !due.is_empty() {
                    drop(guard);
                    for waker in due {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                            waker.wake();
                        }));
                    }
                    guard = match w.state.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    continue;
                }
                let next_wait = guard
                    .heap
                    .peek()
                    .map(|Reverse(top)| top.deadline.saturating_duration_since(Instant::now()));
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
    if spawned.is_err() {
        return false;
    }
    wheel.thread_started.store(true, Ordering::Release);
    true
}

fn global_timer_wheel() -> &'static TimerWheel {
    static WHEEL: OnceLock<TimerWheel> = OnceLock::new();
    let wheel = WHEEL.get_or_init(|| TimerWheel {
        state: Mutex::new(TimerWheelState {
            heap: BinaryHeap::new(),
            active_slots: BTreeMap::new(),
        }),
        cv: Condvar::new(),
        next_slot_id: AtomicU64::new(1),
        next_generation: AtomicU64::new(1),
        thread_started: AtomicBool::new(false),
    });
    let _ = ensure_timer_thread_running(wheel);
    wheel
}

fn allocate_timer_slot() -> u64 {
    global_timer_wheel()
        .next_slot_id
        .fetch_add(1, Ordering::Relaxed)
}

fn cancel_timer_slot(slot_id: u64) {
    let wheel = global_timer_wheel();
    let mut guard = match wheel.state.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    guard.active_slots.remove(&slot_id);
    prune_stale_heap_entries(&mut guard);
}

fn schedule_deadline_wake_slot(slot_id: u64, deadline: Instant, waker: &Waker) {
    let now = Instant::now();
    if deadline <= now {
        cancel_timer_slot(slot_id);
        waker.wake_by_ref();
        return;
    }
    let wheel = global_timer_wheel();
    if !ensure_timer_thread_running(wheel) {
        // Fallback if OS thread creation failed: never panic or hang silently.
        waker.wake_by_ref();
        return;
    }
    let mut guard = match wheel.state.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    if let Some((existing_deadline, _, existing_waker)) = guard.active_slots.get_mut(&slot_id)
        && *existing_deadline == deadline
    {
        if !existing_waker.will_wake(waker) {
            *existing_waker = waker.clone();
        }
        return;
    }
    let generation = wheel.next_generation.fetch_add(1, Ordering::Relaxed);
    let should_notify = guard
        .heap
        .peek()
        .is_none_or(|Reverse(top)| deadline < top.deadline);
    guard
        .active_slots
        .insert(slot_id, (deadline, generation, waker.clone()));
    guard.heap.push(Reverse(TimerEntry {
        deadline,
        slot_id,
        generation,
    }));
    prune_stale_heap_entries(&mut guard);
    if should_notify {
        wheel.cv.notify_one();
    }
}

// ============================================================================
// Wakeable Cancellation Token
// ============================================================================

struct CancellationInner {
    cancelled: AtomicBool,
    next_id: AtomicU64,
    wakers: Mutex<BTreeMap<u64, Waker>>,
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
                next_id: AtomicU64::new(1),
                wakers: Mutex::new(BTreeMap::new()),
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
            for (_, waker) in wakers {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    waker.wake();
                }));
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
        if !guard.values().any(|w| w.will_wake(waker)) {
            let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
            guard.insert(id, waker.clone());
        }
    }

    /// Registers or updates `waker` under a monotonic handle ID so callers can
    /// remove it via [`Self::unregister_waker`] on drop without leaking wakers
    /// on long-lived shared tokens.
    pub fn register_waker_id(&self, existing_id: Option<u64>, waker: &Waker) -> Option<u64> {
        if self.is_cancelled() {
            waker.wake_by_ref();
            return None;
        }
        let mut guard = match self.inner.wakers.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        if self.is_cancelled() {
            drop(guard);
            waker.wake_by_ref();
            return None;
        }
        if let Some(id) = existing_id {
            if let Some(slot) = guard.get_mut(&id) {
                if !slot.will_wake(waker) {
                    *slot = waker.clone();
                }
            } else {
                guard.insert(id, waker.clone());
            }
            Some(id)
        } else {
            let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
            guard.insert(id, waker.clone());
            Some(id)
        }
    }

    /// Removes a previously registered waker handle returned by [`Self::register_waker_id`].
    pub fn unregister_waker(&self, id: u64) {
        let mut guard = match self.inner.wakers.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        guard.remove(&id);
    }

    /// Returns the number of currently registered wakers (for diagnostics and tests).
    pub fn registered_waker_count(&self) -> usize {
        let guard = match self.inner.wakers.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        guard.len()
    }

    /// Returns a future that resolves once [`Self::cancel`] has been called.
    pub fn cancelled(&self) -> CancelledFuture {
        CancelledFuture {
            token: self.clone(),
            waker_id: None,
        }
    }
}

/// Future returned by [`SsrCancellationToken::cancelled`].
pub struct CancelledFuture {
    token: SsrCancellationToken,
    waker_id: Option<u64>,
}

impl Future for CancelledFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if this.token.is_cancelled() {
            if let Some(id) = this.waker_id.take() {
                this.token.unregister_waker(id);
            }
            return Poll::Ready(());
        }
        this.waker_id = this.token.register_waker_id(this.waker_id, cx.waker());
        if this.token.is_cancelled() {
            if let Some(id) = this.waker_id.take() {
                this.token.unregister_waker(id);
            }
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl Drop for CancelledFuture {
    fn drop(&mut self) {
        if let Some(id) = self.waker_id.take() {
            self.token.unregister_waker(id);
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
    pub fn acquire_async(self: &Arc<Self>, cancel: SsrCancellationToken) -> AcquirePermitFuture {
        AcquirePermitFuture {
            limiter: Arc::clone(self),
            cancel,
            waiter_id: None,
            cancel_waker_id: None,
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
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                waker.wake();
            }));
        }
    }

    fn cancel_waiter(&self, id: u64) {
        let next_waker = {
            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            let before = guard.waiters.len();
            guard.waiters.retain(|(wid, _)| *wid != id);
            let was_still_queued = guard.waiters.len() < before;
            // If `release()` already popped this waiter and woke it, and this
            // waiter was cancelled or dropped before polling again to claim the
            // permit, forward the wakeup to the next waiter so no permit is lost!
            if !was_still_queued && guard.available > 0 {
                guard.waiters.pop_front().map(|(_, w)| w)
            } else {
                None
            }
        };
        if let Some(waker) = next_waker {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                waker.wake();
            }));
        }
    }
}

/// Future returned by [`SsrConcurrencyLimiter::acquire_async`].
pub struct AcquirePermitFuture {
    limiter: Arc<SsrConcurrencyLimiter>,
    cancel: SsrCancellationToken,
    waiter_id: Option<u64>,
    cancel_waker_id: Option<u64>,
}

impl Future for AcquirePermitFuture {
    type Output = Option<SsrConcurrencyPermit>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if this.cancel.is_cancelled() {
            if let Some(cid) = this.cancel_waker_id.take() {
                this.cancel.unregister_waker(cid);
            }
            if let Some(id) = this.waiter_id.take() {
                this.limiter.cancel_waiter(id);
            }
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
            drop(guard);
            if let Some(cid) = this.cancel_waker_id.take() {
                this.cancel.unregister_waker(cid);
            }
            return Poll::Ready(Some(SsrConcurrencyPermit {
                limiter: Arc::clone(&this.limiter),
            }));
        }
        match this.waiter_id {
            Some(id) => {
                if let Some((_, existing_waker)) =
                    guard.waiters.iter_mut().find(|(wid, _)| *wid == id)
                {
                    if !existing_waker.will_wake(cx.waker()) {
                        *existing_waker = cx.waker().clone();
                    }
                } else {
                    // Preserve FIFO head priority if `release()` already popped this waiter
                    // while another task grabbed the permit before we polled.
                    guard.waiters.push_front((id, cx.waker().clone()));
                }
            }
            None => {
                let id = guard.next_id;
                guard.next_id = guard.next_id.wrapping_add(1);
                this.waiter_id = Some(id);
                guard.waiters.push_back((id, cx.waker().clone()));
            }
        }
        drop(guard);
        this.cancel_waker_id = this
            .cancel
            .register_waker_id(this.cancel_waker_id, cx.waker());
        if this.cancel.is_cancelled() {
            if let Some(cid) = this.cancel_waker_id.take() {
                this.cancel.unregister_waker(cid);
            }
            if let Some(id) = this.waiter_id.take() {
                this.limiter.cancel_waiter(id);
            }
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    }
}

impl Drop for AcquirePermitFuture {
    fn drop(&mut self) {
        if let Some(cid) = self.cancel_waker_id.take() {
            self.cancel.unregister_waker(cid);
        }
        if let Some(id) = self.waiter_id.take() {
            self.limiter.cancel_waiter(id);
        }
    }
}

// ============================================================================
// Async Output Sink & Bounded Backpressure Channel
// ============================================================================

/// Executor-agnostic asynchronous output sink for chunked SSR streaming.
pub trait AsyncSsrOutput: Send {
    /// Observe the exact escaped JSON text before writing a replay batch.
    /// Discard observations on failure. Only a successful terminal report
    /// establishes completion. Never share replay contents across documents.
    fn replay_batch(&mut self, _dom_prefix: &str, _json: &str) -> io::Result<()> {
        Ok(())
    }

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

fn wake_all_safely(wakers: Vec<Waker>) {
    for w in wakers {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            w.wake();
        }));
    }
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
        wake_all_safely(rx_wakers);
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
        wake_all_safely(tx_wakers);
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
        wake_all_safely(tx_wakers);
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
            wake_all_safely(tx_wakers);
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
            wake_all_safely(rx_wakers);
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
    pub credential_mode: SsrCredentialModeKind,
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
            let mut no_sync_fetch = |_req: SsrMediatedFetchRequest| {
                Err(SsrMediatedFetchError::Denied(
                    "sync trusted capability cannot perform mediated fetch inside async SSR without AsyncSsrTrustedCapability"
                        .to_owned(),
                ))
            };
            let deadline_ms = ctx.remaining_deadline.as_millis().min(u128::from(u64::MAX)) as u64;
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
                credential_mode: ctx.credential_mode,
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

    fn init_relays(&mut self, payload: &[u8]) -> io::Result<()> {
        let rc = self.broker.init_relays(payload);
        if rc <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "broker_init_relays rejected manifest.relays (AI-06 uncovered or invalid, rc={rc})"
                ),
            ));
        }
        Ok(())
    }

    fn retire_actor(&mut self, actor_idx: u32) -> i32 {
        self.broker.retire_actor(actor_idx)
    }

    fn begin_relay_drain(&mut self) -> i32 {
        self.broker.begin_relay_drain()
    }

    fn route_store_write_batch(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        self.broker.route_store_write_batch(payload)
    }
}

struct LockedBrokerRelayOps<'a, B: BrokerEngine> {
    broker: &'a Mutex<OwnedBrokerSession<B>>,
}

impl<B: BrokerEngine> BrokerRelayOps for LockedBrokerRelayOps<'_, B> {
    fn begin_relay_drain(&mut self) -> i32 {
        match self.broker.lock() {
            Ok(mut b) => b.begin_relay_drain(),
            Err(_) => 0,
        }
    }

    fn route_store_write_batch(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        match self.broker.lock() {
            Ok(mut b) => b.route_store_write_batch(payload),
            Err(_) => (0, vec![0; 9]),
        }
    }

    fn retire_actor(&mut self, actor_idx: u32) -> i32 {
        match self.broker.lock() {
            Ok(mut b) => b.retire_actor(actor_idx),
            Err(_) => 0,
        }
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
    let existing_pairs: Vec<(String, String)> = query_req
        .headers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    match credential_mode {
        AsyncSsrCredentialMode::None => Err((
            "auth_required",
            "route requires host credentials (AsyncSsrCredentialMode::None)".to_owned(),
        )),
        AsyncSsrCredentialMode::InProcessAuthorized => {
            if allow_in_process_authorized {
                prevalidate_credential_route(route, &query_req.url, &existing_pairs)
                    .map_err(|err| (err.code(), err.to_string()))?;
                Ok(())
            } else {
                Err((
                    "auth_required",
                    "route requires HttpHeaders credential provider".to_owned(),
                ))
            }
        }
        AsyncSsrCredentialMode::HttpHeaders(provider) => {
            prevalidate_credential_route(route, &query_req.url, &existing_pairs)
                .map_err(|err| (err.code(), err.to_string()))?;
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
                .map_err(|err| (err.code(), err.safe_message().to_owned()))?;
            let validated = validate_and_prepare_credential_headers(
                route,
                &creds,
                &query_req.headers,
                &query_req.url,
                query_req.body.as_deref().map_or(0, <[u8]>::len),
                query_req.origin.as_deref(),
            )?;
            for (k, v) in validated {
                query_req.headers.insert(k, v);
            }
            Ok(())
        }
    }
}

struct AsyncWorkerMediatedFetcher<
    B: BrokerEngine + Send + 'static,
    T: AsyncSsrTransport + ?Sized + 'static,
> {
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
            {
                let mut st = self.state.lock().map_err(|_| {
                    SsrMediatedFetchError::Unavailable("state lock poisoned".to_owned())
                })?;
                if self.route.local_only {
                    st.broker_denied = true;
                    return Err(SsrMediatedFetchError::Denied(
                        "WASM_BROKER_DENIED: local-only capability has no transport authority"
                            .to_owned(),
                    ));
                }
                if st.dispatched {
                    st.broker_denied = true;
                    return Err(SsrMediatedFetchError::Denied(
                        "WASM_BROKER_DENIED: unauthorized or replayed fetch".to_owned(),
                    ));
                }
                if let Some(err) = st.sticky_failure() {
                    return Err(err);
                }
                if self.cancel.is_cancelled() {
                    st.cancelled = true;
                    return Err(SsrMediatedFetchError::Cancelled);
                }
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
                let mut b = self.broker.lock().map_err(|_| {
                    SsrMediatedFetchError::Unavailable("broker lock poisoned".to_owned())
                })?;
                b.issue(&self.opened, canonical.wire_req).map_err(|e| {
                    let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
                    st.broker_denied = true;
                    SsrMediatedFetchError::Denied(e.to_string())
                })?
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
                {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    match code {
                        "auth_required" => st.auth_required_failure = Some(msg.clone()),
                        "budget" => {
                            st.request_budget_denied = true;
                            st.budget_failure = Some(msg.clone());
                        }
                        "cancelled" => st.cancelled = true,
                        "denied" => st.broker_denied = true,
                        _ => st.credential_unavailable = Some(msg.clone()),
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

            // Recompute remaining transport deadline after credential acquisition so
            // credential latency is deducted from the budget handed to `execute_http_async`.
            if self.cancel.is_cancelled() {
                if let Ok(mut st) = self.state.lock() {
                    st.cancelled = true;
                }
                return Err(SsrMediatedFetchError::Cancelled);
            }
            let Some(post_cred_rem) = self
                .deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                if let Ok(mut st) = self.state.lock() {
                    st.cancelled = true;
                }
                return Err(SsrMediatedFetchError::Cancelled);
            };
            let (_, post_cred_ms) = clamp_remaining_budget(post_cred_rem, self.route.deadline_ms);
            canonical.query_req.deadline_ms = post_cred_ms;

            {
                let mut st = self.state.lock().map_err(|_| {
                    SsrMediatedFetchError::Unavailable("state lock poisoned".to_owned())
                })?;
                if st.dispatched {
                    st.broker_denied = true;
                    return Err(SsrMediatedFetchError::Denied(
                        "WASM_BROKER_DENIED: unauthorized or replayed fetch".to_owned(),
                    ));
                }
                if let Some(err) = st.sticky_failure() {
                    return Err(err);
                }
                if self.transport.defers_all_queries() {
                    st.deferred = true;
                    return Err(SsrMediatedFetchError::Deferred);
                }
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
            if cancel.is_cancelled() {
                return AsyncQueryOutcome::Cancelled;
            }
            let Some(post_cred_rem) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return AsyncQueryOutcome::TimedOut;
            };
            let (_, post_cred_ms) = clamp_remaining_budget(post_cred_rem, route.deadline_ms);
            query_req.deadline_ms = post_cred_ms;
            if transport.defers_all_queries() {
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }
            let outcome = transport
                .execute_query_async(query_req, cancel.clone())
                .await;
            if cancel.is_cancelled() {
                return AsyncQueryOutcome::Cancelled;
            }
            match &outcome {
                SsrQueryOutcome::Error { code, .. } if code == "cancelled" => {
                    AsyncQueryOutcome::Cancelled
                }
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
            if cancel.is_cancelled() {
                return AsyncQueryOutcome::Cancelled;
            }
            let Some(post_cred_rem) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return AsyncQueryOutcome::TimedOut;
            };
            let (_, post_cred_ms) = clamp_remaining_budget(post_cred_rem, route.deadline_ms);
            query_req.deadline_ms = post_cred_ms;
            if transport.defers_all_queries() {
                return AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }
            let resp = match transport
                .execute_http_async(query_req, cancel.clone())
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
                credential_mode: credential_mode.kind(),
                fetcher,
            };
            let raw_outcome = capability.invoke_async(ctx).await;
            if cancel.is_cancelled() {
                return AsyncQueryOutcome::Cancelled;
            }
            let final_state = {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *guard)
            };
            let pre_fetch_cancelled = !final_state.cancelled
                && !final_state.dispatched
                && matches!(&raw_outcome, SsrQueryOutcome::Error { code, .. } if code == "cancelled");
            match finalize_trusted_host_outcome(
                &route,
                final_state,
                raw_outcome,
                &resource_admission,
            ) {
                Some(resolved) => AsyncQueryOutcome::Outcome(resolved),
                None => {
                    if pre_fetch_cancelled || cancel.is_cancelled() || Instant::now() < deadline {
                        AsyncQueryOutcome::Cancelled
                    } else {
                        AsyncQueryOutcome::TimedOut
                    }
                }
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

                    if cancel.is_cancelled() {
                        return AsyncQueryOutcome::Cancelled;
                    }
                    let Some(post_cred_rem) = deadline
                        .checked_duration_since(Instant::now())
                        .filter(|d| !d.is_zero())
                    else {
                        return AsyncQueryOutcome::TimedOut;
                    };
                    let (_, post_cred_ms) =
                        clamp_remaining_budget(post_cred_rem, route.deadline_ms);
                    canonical.query_req.deadline_ms = post_cred_ms;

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
                    let filtered_headers: Vec<(String, String)> = resp
                        .headers
                        .iter()
                        .filter(|(k, _)| !k.eq_ignore_ascii_case("set-cookie"))
                        .cloned()
                        .collect();
                    let on_resp_rc = inst.on_response_with_headers(
                        u32::from(resp.status),
                        &filtered_headers,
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
                                        return AsyncQueryOutcome::Outcome(
                                            SsrQueryOutcome::Error {
                                                code: "protocol".to_owned(),
                                                message: reason,
                                            },
                                        );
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
    manifest: &WasmManifest,
    dom_prefix: &str,
    chunks: &[SsrChunk],
    replay_entries: &[ReplayEntry],
    report: &mut SsrStreamReport,
) -> io::Result<usize> {
    if chunks.is_empty() && replay_entries.is_empty() {
        return Ok(0);
    }
    let (out, replay_bytes) =
        format_update_chunk_string(manifest, dom_prefix, chunks, replay_entries, |json| {
            output.replay_batch(dom_prefix, json)
        })?;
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

struct ActorDisposeGuard<A: ActorEngine + Send> {
    actor: A,
    disposed: bool,
}

impl<A: ActorEngine + Send> ActorDisposeGuard<A> {
    fn new(actor: A) -> Self {
        Self {
            actor,
            disposed: false,
        }
    }

    fn dispose_now(&mut self) {
        if !self.disposed {
            self.disposed = true;
            let _ = self.actor.dispose();
        }
    }
}

impl<A: ActorEngine + Send> std::ops::Deref for ActorDisposeGuard<A> {
    type Target = A;
    fn deref(&self) -> &Self::Target {
        &self.actor
    }
}

impl<A: ActorEngine + Send> std::ops::DerefMut for ActorDisposeGuard<A> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.actor
    }
}

impl<A: ActorEngine + Send> Drop for ActorDisposeGuard<A> {
    fn drop(&mut self) {
        self.dispose_now();
    }
}

struct AsyncLoopGuard<B: BrokerEngine + Send + 'static> {
    broker: Arc<Mutex<OwnedBrokerSession<B>>>,
    active_queries: Vec<ActiveAsyncQuery>,
    queued_queries: VecDeque<QueuedAsyncQuery>,
    dispositions: BTreeMap<u32, EffectDisposition>,
    timer_slot_id: u64,
    cancel_token: SsrCancellationToken,
    cancel_waker_id: Option<u64>,
    disposed: bool,
}

impl<B: BrokerEngine + Send + 'static> AsyncLoopGuard<B> {
    fn new(broker: Arc<Mutex<OwnedBrokerSession<B>>>, cancel_token: SsrCancellationToken) -> Self {
        Self {
            broker,
            active_queries: Vec::new(),
            queued_queries: VecDeque::new(),
            dispositions: BTreeMap::new(),
            timer_slot_id: allocate_timer_slot(),
            cancel_token,
            cancel_waker_id: None,
            disposed: false,
        }
    }

    fn has_seen_effect(&self, effect_id: u32) -> bool {
        self.dispositions.contains_key(&effect_id)
            || self.active_queries.iter().any(|q| q.effect_id == effect_id)
            || self.queued_queries.iter().any(|q| q.effect_id == effect_id)
    }

    fn transition(&mut self, effect_id: u32, next: EffectDisposition) -> bool {
        transition_effect_disposition(&mut self.dispositions, effect_id, next)
    }

    fn queue_query(&mut self, q: QueuedAsyncQuery) -> bool {
        if !self.transition(q.effect_id, EffectDisposition::Queued) {
            if let Ok(mut b) = self.broker.lock() {
                let _ = b.cancel(&q.opened);
            }
            return false;
        }
        self.queued_queries.push_back(q);
        true
    }

    fn cancel_all(&mut self, final_disp: EffectDisposition) -> usize {
        let mut count = 0usize;
        for q in self.active_queries.drain(..) {
            q.cancel.cancel();
            if let Ok(mut b) = self.broker.lock() {
                let _ = b.cancel(&q.opened);
            }
            let _ = transition_effect_disposition(&mut self.dispositions, q.effect_id, final_disp);
            count += 1;
        }
        while let Some(q) = self.queued_queries.pop_front() {
            if let Ok(mut b) = self.broker.lock() {
                let _ = b.cancel(&q.opened);
            }
            let _ = transition_effect_disposition(&mut self.dispositions, q.effect_id, final_disp);
            count += 1;
        }
        count
    }

    fn dispose_now(&mut self) {
        if !self.disposed {
            self.disposed = true;
            let _ = self.cancel_all(EffectDisposition::Cancelled);
            if let Some(waker_id) = self.cancel_waker_id.take() {
                self.cancel_token.unregister_waker(waker_id);
            }
            cancel_timer_slot(self.timer_slot_id);
            if let Ok(mut b) = self.broker.lock() {
                let _ = b.dispose();
            }
        }
    }
}

impl<B: BrokerEngine + Send + 'static> Drop for AsyncLoopGuard<B> {
    fn drop(&mut self) {
        self.dispose_now();
    }
}

/// Streams a complete progressive HTML5 document asynchronously using explicit
/// [`ActorEngine`] and [`BrokerEngine`] instances.
pub async fn stream_page_async_with_engines<O, A, B, T>(
    prepared: &PreparedBundle,
    req: &AsyncSsrRequest,
    actor: A,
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
    let mut actor = ActorDisposeGuard::new(actor);

    let cap_flags = actor.capabilities_flags();
    if (cap_flags & CAP_SSR_HTML) == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "actor engine does not advertise CAP_SSR_HTML",
        ));
    }

    if !is_safe_dom_prefix(&base_req.dom_prefix) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid SSR dom_prefix `{}`", base_req.dom_prefix),
        ));
    }

    let resolved_page = base_req
        .page_options
        .resolve(&bundle.manifest.base_path, &bundle.manifest.origins)?;
    let resolved_csp = resolve_page_csp(bundle, &resolved_page)?;

    if req.cancellation.is_cancelled() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "SSR request cancelled before render start",
        ));
    }
    if let Some(validator) = &base_req.context_validator
        && !validator()
    {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "SSR host context invalidated before render start",
        ));
    }

    if is_option_b_per_actor(bundle) {
        let res = stream_page_async_option_b(
            prepared,
            req,
            broker,
            transport,
            output,
            render_start,
            resolved_page,
            resolved_csp,
        )
        .await;
        actor.dispose_now();
        return res;
    }

    // 1. Initialize fresh per-request broker session under an RAII drop guard.
    let owned_broker = Arc::new(Mutex::new(OwnedBrokerSession::initialize_from_encoded(
        broker,
        prepared.broker_init_bytes(),
        prepared.broker_check_plan_bytes(),
        bundle.manifest.actor_count,
    )?));
    let mut loop_guard = AsyncLoopGuard::new(Arc::clone(&owned_broker), req.cancellation.clone());

    // 2. Load WIR only when CAP_NEEDS_WIR is set.
    if (cap_flags & CAP_NEEDS_WIR) != 0 {
        let Some(wir) = bundle.wir_bytes.as_deref() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "actor engine requires app.wir (CAP_NEEDS_WIR) but bundle has no wir bytes",
            ));
        };
        validate_wir_header(wir, bundle.manifest.value_profile)?;
        let rc = actor.load_program(wir);
        if rc < 0 {
            return Err(io::Error::other(format!(
                "actor_load_program failed with rc={rc}"
            )));
        }
    }

    // 3. Configure per-request DOM prefix and SSR context.
    let prefix_rc = actor.set_dom_prefix(&base_req.dom_prefix);
    if prefix_rc < 0 {
        return Err(io::Error::other(format!(
            "actor_set_dom_prefix failed with rc={prefix_rc}"
        )));
    }
    let ssr_ctx = build_ssr_context_for_bases(
        &bundle.manifest,
        &resolved_page.application_base,
        &resolved_page.asset_base,
        bundle.has_explicit_grants,
    );
    let ctx_bytes = encode_ssr_context(&ssr_ctx);
    let ctx_rc = actor.set_ssr_context(&ctx_bytes);
    if ctx_rc < 0 {
        return Err(io::Error::other(format!(
            "actor_set_ssr_context failed with rc={ctx_rc}"
        )));
    }

    // 4. Mount actor in SSR mode.
    let runtime_profile: RuntimeValueProfile = prepared.runtime_profile();
    let (mount_rc, mount_bytes) = actor.mount_ssr();
    if mount_rc != 0 {
        return Err(io::Error::other(format!(
            "actor_mount_ssr failed with rc={mount_rc}"
        )));
    }
    let mount_frame: SsrResponseFrame =
        decode_ssr_frame_with_profile(&mount_bytes, runtime_profile)
            .map_err(|e| io::Error::other(format!("decode mount WSRM frame failed with rc={e}")))?;

    let mut report = SsrStreamReport::default();

    // 5. Flush Chunk 1 immediately BEFORE awaiting any query I/O!
    let shell_html = format_shell_chunk(
        bundle,
        base_req,
        &resolved_page,
        &resolved_csp,
        &mount_frame.chunks,
    )?;
    let shell_len = shell_html.len();
    report.shell_prep_us = render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    output.write_chunk(shell_html.into_bytes()).await?;
    output.flush().await?;
    report.time_to_first_flush_us =
        render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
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
    let mut replay_steps: usize = 0;
    let mut emitted_replay_bytes: usize = 0;
    let mut pending_permit: Option<SsrConcurrencyPermit> = None;
    let mut io_aborted: Option<io::Error> = None;

    let context_valid = || {
        base_req
            .context_validator
            .as_ref()
            .is_none_or(|validator| validator())
    };

    loop {
        if req.cancellation.is_cancelled() || !context_valid() {
            report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
            break;
        }

        // 6a. Drain newly emitted actor effects.
        let mut sync_chunks: Vec<SsrChunk> = Vec::new();
        let mut sync_replays: Vec<ReplayEntry> = Vec::new();

        while let Some(effect) = pending_effects.pop_front() {
            match effect {
                EffectIntent::Cancel { effect_id } => {
                    if let Some(pos) = loop_guard
                        .active_queries
                        .iter()
                        .position(|q| q.effect_id == effect_id)
                    {
                        let q = loop_guard.active_queries.remove(pos);
                        q.cancel.cancel();
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&q.opened);
                        }
                        let _ = loop_guard.transition(effect_id, EffectDisposition::Cancelled);
                        report.queries_cancelled += 1;
                    }
                    if let Some(pos) = loop_guard
                        .queued_queries
                        .iter()
                        .position(|q| q.effect_id == effect_id)
                        && let Some(q) = loop_guard.queued_queries.remove(pos)
                    {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&q.opened);
                        }
                        let _ = loop_guard.transition(effect_id, EffectDisposition::Cancelled);
                        report.queries_cancelled += 1;
                    }
                }
                EffectIntent::Timer { .. } => {
                    if verified_classify_ssr_effect(SsrOpKind::Timer) == SsrEffectDecision::Defer {
                        report.timers_deferred += 1;
                    }
                }
                EffectIntent::RelayStoreWrite { .. } | EffectIntent::RelayInvalidate { .. } => {
                    // Single-VM legacy mode never runs in isolated-actor mode; ignore safely.
                }
                EffectIntent::Fetch {
                    effect_id,
                    actor_idx,
                    op_kind,
                    operation,
                    body_json,
                } => {
                    if replay_steps >= MAX_ACTOR_REPLAY_STEPS_CRATE {
                        break;
                    }
                    if let Some(host_op) = bundle.manifest.host_ops.get(&operation) {
                        if host_op.adapter == "history_watch" {
                            if !matches!(op_kind, OP_STREAM | OP_QUERY)
                                || !is_actor_host_op_authorized(bundle, actor_idx, &operation)
                            {
                                let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    &mut *actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "unauthorized or invalid history_watch host operation",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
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
                            if classify_wire_op_kind(op_kind)
                                != Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery))
                                || !is_actor_host_op_authorized(bundle, actor_idx, &operation)
                            {
                                let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    &mut *actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "unauthorized or invalid session_info host operation",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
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
                        if is_ssr_deferred_host_adapter(&host_op.adapter)
                            && verified_classify_ssr_effect(SsrOpKind::BrowserHostOp)
                                == SsrEffectDecision::Defer
                        {
                            report.host_ops_deferred += 1;
                            continue;
                        }
                    }

                    // Host-configured read-only viewer operations
                    let is_host_viewer_op = base_req
                        .host
                        .as_ref()
                        .is_some_and(|h| h.viewer_operations.contains(&operation));
                    if is_host_viewer_op
                        && classify_wire_op_kind(op_kind)
                            == Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery))
                    {
                        let actor_id = (actor_idx as usize).saturating_add(1);
                        let authorized_query_route = find_actor_grant(bundle, actor_id, &operation)
                            .and_then(|(grant, _, _, route_slot)| {
                                let route = bundle.manifest.routes.get(route_slot)?;
                                let valid = route_slot == grant.plan
                                    && route.slot == route_slot
                                    && grant.kind == 0
                                    && grant.actor == actor_id
                                    && route.kind == "query";
                                if !valid {
                                    return None;
                                }
                                if !matches!(
                                    find_approved_trust(&bundle.manifest, route, &operation),
                                    None | Some("direct_broker" | "trusted_host" | "confined_wasm")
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

                    // Strict read-only classification via verified actor_broker_checked::ssr_mediation
                    match classify_wire_op_kind(op_kind) {
                        Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery)) => {}
                        Some((SsrOpKind::Mutation, SsrEffectDecision::Defer)) => {
                            report.mutations_deferred += 1;
                            continue;
                        }
                        Some((SsrOpKind::Stream, SsrEffectDecision::Defer)) => {
                            report.streams_deferred += 1;
                            continue;
                        }
                        _ => {
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            deliver_denied_effect(
                                &mut *actor,
                                runtime_profile,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "unsupported effect op_kind denied during SSR",
                                &mut replay_steps,
                                &mut sync_chunks,
                                &mut sync_replays,
                                &mut pending_effects,
                            )?;
                            continue;
                        }
                    }
                    if loop_guard.has_seen_effect(effect_id) {
                        report.queries_denied += 1;
                        continue;
                    }

                    let actor_id = (actor_idx as usize).saturating_add(1);
                    let Some((grant, declared_slot, approved_slot, route_slot)) =
                        find_actor_grant(bundle, actor_id, &operation)
                    else {
                        let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                        report.queries_denied += 1;
                        deliver_denied_effect(
                            &mut *actor,
                            runtime_profile,
                            effect_id,
                            actor_idx,
                            operation,
                            body_json,
                            "missing actor grant for SSR query",
                            &mut replay_steps,
                            &mut sync_chunks,
                            &mut sync_replays,
                            &mut pending_effects,
                        )?;
                        continue;
                    };
                    let Some(route) = bundle.manifest.routes.get(route_slot) else {
                        let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                        report.queries_denied += 1;
                        deliver_denied_effect(
                            &mut *actor,
                            runtime_profile,
                            effect_id,
                            actor_idx,
                            operation,
                            body_json,
                            "missing manifest route for SSR query",
                            &mut replay_steps,
                            &mut sync_chunks,
                            &mut sync_replays,
                            &mut pending_effects,
                        )?;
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
                        let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                        report.queries_denied += 1;
                        deliver_denied_effect(
                            &mut *actor,
                            runtime_profile,
                            effect_id,
                            actor_idx,
                            operation,
                            body_json,
                            "invalid query route or grant metadata",
                            &mut replay_steps,
                            &mut sync_chunks,
                            &mut sync_replays,
                            &mut pending_effects,
                        )?;
                        continue;
                    }

                    let approved_cap = find_approved_cap(&bundle.manifest, route, &operation);
                    let approved_trust = approved_cap.map(|c| c.trust.as_str());
                    match approved_trust {
                        Some("direct_broker" | "trusted_host" | "confined_wasm") | None => {}
                        Some("confined_adapter") => {
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            deliver_denied_effect(
                                &mut *actor,
                                runtime_profile,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "confined_adapter trust is not supported on WASM/SSR",
                                &mut replay_steps,
                                &mut sync_chunks,
                                &mut sync_replays,
                                &mut pending_effects,
                            )?;
                            continue;
                        }
                        Some(_) => {
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            deliver_denied_effect(
                                &mut *actor,
                                runtime_profile,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "unsupported capability trust mode denied",
                                &mut replay_steps,
                                &mut sync_chunks,
                                &mut sync_replays,
                                &mut pending_effects,
                            )?;
                            continue;
                        }
                    }

                    if route.ndjson || route.stream_limits.is_some() {
                        let _ = loop_guard.transition(effect_id, EffectDisposition::Deferred);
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
                        active_queries: loop_guard.active_queries.len()
                            + loop_guard.queued_queries.len(),
                    };
                    if !base_req.resource_admission.admits_operation(&admission_req) {
                        let _ = loop_guard.transition(effect_id, EffectDisposition::Deferred);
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
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            };
                            if Instant::now() >= render_deadline {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::TimedOut);
                                report.queries_timed_out += 1;
                                continue;
                            }
                            if loop_guard.active_queries.len() + loop_guard.queued_queries.len()
                                >= MAX_ACTOR_REPLAY_STEPS_CRATE
                            {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }
                            let opened = match owned_broker.lock() {
                                Ok(mut b) => {
                                    b.open_call(actor_id, grant, declared_slot, approved_slot)?
                                }
                                Err(_) => None,
                            };
                            let Some(opened) = opened else {
                                let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    &mut *actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "broker denied trusted_host capability call",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            };
                            let actor_name =
                                resolve_actor_name(bundle, actor_idx, &operation, approved_cap);
                            let _ = loop_guard.queue_query(QueuedAsyncQuery {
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
                            let factory_opt =
                                req.async_capabilities
                                    .as_ref()
                                    .and_then(|reg| reg.lookup_wasm(binding_opt, &operation))
                                    .or_else(|| {
                                        base_req.capabilities.as_ref().and_then(|reg| {
                                            reg.lookup_wasm(binding_opt, &operation)
                                        })
                                    });
                            let Some(factory) = factory_opt else {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            };
                            let Some(cap_entry) = approved_cap else {
                                let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    &mut *actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "missing approved manifest capability entry for confined_wasm",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            };
                            if let Err(pin_err) =
                                validate_wasm_cap_pins(cap_entry, factory.as_ref())
                            {
                                let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    &mut *actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    &pin_err,
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            }
                            if Instant::now() >= render_deadline {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::TimedOut);
                                report.queries_timed_out += 1;
                                continue;
                            }
                            if loop_guard.active_queries.len() + loop_guard.queued_queries.len()
                                >= MAX_ACTOR_REPLAY_STEPS_CRATE
                            {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }
                            let opened = match owned_broker.lock() {
                                Ok(mut b) => {
                                    b.open_call(actor_id, grant, declared_slot, approved_slot)?
                                }
                                Err(_) => None,
                            };
                            let Some(opened) = opened else {
                                let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    &mut *actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "broker denied confined_wasm capability call",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            };
                            let _ = loop_guard.queue_query(QueuedAsyncQuery {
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
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }
                            if route.credential_headers.is_empty() && transport.defers_all_queries()
                            {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }
                            if Instant::now() >= render_deadline {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::TimedOut);
                                report.queries_timed_out += 1;
                                continue;
                            }
                            if loop_guard.active_queries.len() + loop_guard.queued_queries.len()
                                >= MAX_ACTOR_REPLAY_STEPS_CRATE
                            {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }
                            let opened = match owned_broker.lock() {
                                Ok(mut b) => {
                                    b.open_call(actor_id, grant, declared_slot, approved_slot)?
                                }
                                Err(_) => None,
                            };
                            let Some(opened) = opened else {
                                let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    &mut *actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "broker denied query open_call",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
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
                                Err((err_code, err_msg)) => {
                                    if let Ok(mut b) = owned_broker.lock() {
                                        let _ = b.cancel(&opened);
                                    }
                                    if err_code == "denied" {
                                        let _ = loop_guard
                                            .transition(effect_id, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                    } else {
                                        let _ = loop_guard
                                            .transition(effect_id, EffectDisposition::Failed);
                                        report.queries_failed += 1;
                                    }
                                    deliver_error_effect(
                                        &mut *actor,
                                        runtime_profile,
                                        effect_id,
                                        actor_idx,
                                        operation,
                                        body_json,
                                        err_code,
                                        &err_msg,
                                        &mut replay_steps,
                                        &mut sync_chunks,
                                        &mut sync_replays,
                                        &mut pending_effects,
                                    )?;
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
                                let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    &mut *actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "broker denied query issue",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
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
                            let _ = loop_guard.queue_query(QueuedAsyncQuery {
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
                &bundle.manifest,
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
                    report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
                    io_aborted = Some(err);
                    break;
                }
            }
        }

        if replay_steps >= MAX_ACTOR_REPLAY_STEPS_CRATE {
            report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
            break;
        }

        // 6b. Launch queued queries up to per-render and process-wide concurrency limits.
        while loop_guard.active_queries.len() < max_concurrency {
            let Some(q) = loop_guard.queued_queries.pop_front() else {
                break;
            };
            let Some(rem) = render_deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                if let Ok(mut b) = owned_broker.lock() {
                    let _ = b.cancel(&q.opened);
                }
                let _ = loop_guard.transition(q.effect_id, EffectDisposition::TimedOut);
                report.queries_timed_out += 1;
                continue;
            };

            let permit = if let Some(p) = pending_permit.take() {
                Some(p)
            } else if let Some(limiter) = &req.global_limiter {
                match limiter.try_acquire() {
                    Some(p) => Some(p),
                    None => {
                        loop_guard.queued_queries.push_front(q);
                        break;
                    }
                }
            } else {
                None
            };

            if !loop_guard.transition(q.effect_id, EffectDisposition::InFlight) {
                if let Ok(mut b) = owned_broker.lock() {
                    let _ = b.cancel(&q.opened);
                }
                continue;
            }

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
            loop_guard.active_queries.push(ActiveAsyncQuery {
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
            report.max_observed_concurrency = report
                .max_observed_concurrency
                .max(loop_guard.active_queries.len());
        }

        if loop_guard.active_queries.is_empty() && loop_guard.queued_queries.is_empty() {
            break;
        }

        // 6c. Poll all active query futures concurrently + global permit waiter + deadlines + cancellation.
        let need_global_permit = loop_guard.active_queries.len() < max_concurrency
            && !loop_guard.queued_queries.is_empty()
            && pending_permit.is_none()
            && req.global_limiter.is_some();
        let mut permit_fut = need_global_permit
            .then(|| {
                req.global_limiter
                    .as_ref()
                    .map(|l| l.acquire_async(req.cancellation.clone()))
            })
            .flatten();

        let timer_slot_id = loop_guard.timer_slot_id;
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
            for (idx, q) in loop_guard.active_queries.iter().enumerate() {
                if now >= q.deadline {
                    return Poll::Ready(DriverEvent::QueryTimedOut(idx));
                }
                if q.deadline < nearest_deadline {
                    nearest_deadline = q.deadline;
                }
            }

            // Poll every active query future so all in-flight queries progress concurrently!
            for (idx, q) in loop_guard.active_queries.iter_mut().enumerate() {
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

            // Register wakeups for cancellation (tracked by ID for cleanup on drop)
            // and the nearest deadline (deduplicated per render slot).
            loop_guard.cancel_waker_id = req
                .cancellation
                .register_waker_id(loop_guard.cancel_waker_id, cx.waker());
            schedule_deadline_wake_slot(timer_slot_id, nearest_deadline, cx.waker());
            Poll::Pending
        })
        .await;
        // Deregister any pending global-limiter waiter BEFORE `match event`
        // releases `_permit` so `SsrConcurrencyLimiter::release()` wakes a
        // waiting peer render immediately instead of stranding the permit on
        // this render while it suspends on bounded output backpressure.
        drop(permit_fut);

        match event {
            DriverEvent::PermitAvailable(permit) => {
                pending_permit = Some(permit);
                continue;
            }
            DriverEvent::Cancelled | DriverEvent::ContextInvalidated => {
                report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
                break;
            }
            DriverEvent::RenderDeadlineExpired => {
                report.queries_timed_out += loop_guard.cancel_all(EffectDisposition::TimedOut);
                break;
            }
            DriverEvent::QueryTimedOut(idx) => {
                let entry = loop_guard.active_queries.remove(idx);
                entry.cancel.cancel();
                if let Ok(mut b) = owned_broker.lock() {
                    let _ = b.cancel(&entry.opened);
                }
                let _ = loop_guard.transition(entry.effect_id, EffectDisposition::TimedOut);
                report.queries_timed_out += 1;
            }
            DriverEvent::QueryCompleted(idx, outcome) => {
                // Release concurrency permit and drop the completed query future
                // immediately BEFORE any potentially backpressured client flush.
                let ActiveAsyncQuery {
                    effect_id,
                    actor_idx,
                    operation,
                    body_json,
                    max_response_bytes,
                    raw_response_budget_enforced,
                    deadline: _,
                    opened,
                    cancel: _,
                    _permit,
                    fut,
                } = loop_guard.active_queries.remove(idx);
                drop(_permit);
                drop(fut);
                match outcome {
                    AsyncQueryOutcome::TimedOut => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&opened);
                        }
                        let _ = loop_guard.transition(effect_id, EffectDisposition::TimedOut);
                        report.queries_timed_out += 1;
                    }
                    AsyncQueryOutcome::Cancelled => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&opened);
                        }
                        let _ = loop_guard.transition(effect_id, EffectDisposition::Cancelled);
                        report.queries_cancelled += 1;
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer) => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&opened);
                        }
                        let _ = loop_guard.transition(effect_id, EffectDisposition::Deferred);
                        report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                        report.queries_deferred += 1;
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::OkJson(json_payload)) => {
                        if !raw_response_budget_enforced
                            && let Some(limit) = max_response_bytes
                            && json_payload.len() > limit
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                json_payload.len(),
                                limit
                            );
                            let Some((replay, delivered_msg)) = admit_error_replay(
                                &base_req.resource_admission,
                                &base_req.dom_prefix,
                                emitted_replay_bytes,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "budget".to_owned(),
                                err_msg,
                            )?
                            else {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "budget", &delivered_msg);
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
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Completed);
                                match flush_async_update_chunk(
                                    output,
                                    &bundle.manifest,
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
                                        report.queries_cancelled +=
                                            loop_guard.cancel_all(EffectDisposition::Cancelled);
                                        io_aborted = Some(err);
                                        break;
                                    }
                                }
                                pending_effects.extend(frame.effects);
                            } else if loop_guard.transition(effect_id, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                            continue;
                        }
                        let replay = ReplayEntry {
                            effect_id,
                            actor: actor_idx,
                            op: operation,
                            body: body_json,
                            kind: "ok",
                            variant: None,
                            payload: Some(json_payload),
                            code: None,
                            message: None,
                        };
                        let exact_replay_bytes = serialized_option_a_replay_script_bytes(
                            &base_req.dom_prefix,
                            std::slice::from_ref(&replay),
                        )?;
                        let raw_payload = replay.payload.as_deref().unwrap_or("");
                        if base_req
                            .resource_admission
                            .response_exceeds_ssr_limit(raw_payload.len())
                            || base_req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, exact_replay_bytes)
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        let returned = match owned_broker.lock() {
                            Ok(mut b) => b.complete_return(&opened)?,
                            Err(_) => false,
                        };
                        if !returned {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            let mut denied_chunks = Vec::new();
                            let mut denied_replays = Vec::new();
                            deliver_denied_effect(
                                &mut *actor,
                                runtime_profile,
                                effect_id,
                                replay.actor,
                                replay.op,
                                replay.body,
                                "broker denied query return",
                                &mut replay_steps,
                                &mut denied_chunks,
                                &mut denied_replays,
                                &mut pending_effects,
                            )?;
                            match flush_async_update_chunk(
                                output,
                                &bundle.manifest,
                                &base_req.dom_prefix,
                                &denied_chunks,
                                &denied_replays,
                                &mut report,
                            )
                            .await
                            {
                                Ok(rb) => {
                                    emitted_replay_bytes = emitted_replay_bytes.saturating_add(rb);
                                }
                                Err(err) => {
                                    report.queries_cancelled +=
                                        loop_guard.cancel_all(EffectDisposition::Cancelled);
                                    io_aborted = Some(err);
                                    break;
                                }
                            }
                            continue;
                        }
                        let encoded = encode_deliver_response(effect_id, raw_payload);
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
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Completed);
                            match flush_async_update_chunk(
                                output,
                                &bundle.manifest,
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
                                    report.queries_cancelled +=
                                        loop_guard.cancel_all(EffectDisposition::Cancelled);
                                    io_aborted = Some(err);
                                    break;
                                }
                            }
                            pending_effects.extend(frame.effects);
                        } else if rc != ERR_RUNTIME {
                            let err_msg = format!("actor_deliver_response failed (rc={rc})");
                            let Some((err_replay, delivered_msg)) = admit_error_replay(
                                &base_req.resource_admission,
                                &base_req.dom_prefix,
                                emitted_replay_bytes,
                                effect_id,
                                replay.actor,
                                replay.op,
                                replay.body,
                                "protocol".to_owned(),
                                err_msg,
                            )?
                            else {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "protocol", &delivered_msg);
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
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Completed);
                                match flush_async_update_chunk(
                                    output,
                                    &bundle.manifest,
                                    &base_req.dom_prefix,
                                    &frame.chunks,
                                    &[err_replay],
                                    &mut report,
                                )
                                .await
                                {
                                    Ok(rb) => {
                                        emitted_replay_bytes =
                                            emitted_replay_bytes.saturating_add(rb);
                                    }
                                    Err(err) => {
                                        report.queries_cancelled +=
                                            loop_guard.cancel_all(EffectDisposition::Cancelled);
                                        io_aborted = Some(err);
                                        break;
                                    }
                                }
                                pending_effects.extend(frame.effects);
                            } else if loop_guard.transition(effect_id, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                        } else if loop_guard.transition(effect_id, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Tagged { variant, raw_json }) => {
                        if !raw_response_budget_enforced
                            && let Some(limit) = max_response_bytes
                            && raw_json.len() > limit
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                raw_json.len(),
                                limit
                            );
                            let Some((replay, delivered_msg)) = admit_error_replay(
                                &base_req.resource_admission,
                                &base_req.dom_prefix,
                                emitted_replay_bytes,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "budget".to_owned(),
                                err_msg,
                            )?
                            else {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "budget", &delivered_msg);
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
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Completed);
                                match flush_async_update_chunk(
                                    output,
                                    &bundle.manifest,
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
                                        report.queries_cancelled +=
                                            loop_guard.cancel_all(EffectDisposition::Cancelled);
                                        io_aborted = Some(err);
                                        break;
                                    }
                                }
                                pending_effects.extend(frame.effects);
                            } else if loop_guard.transition(effect_id, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                            continue;
                        }
                        let replay = ReplayEntry {
                            effect_id,
                            actor: actor_idx,
                            op: operation,
                            body: body_json,
                            kind: "tagged",
                            variant: Some(variant),
                            payload: Some(raw_json),
                            code: None,
                            message: None,
                        };
                        let exact_replay_bytes = serialized_option_a_replay_script_bytes(
                            &base_req.dom_prefix,
                            std::slice::from_ref(&replay),
                        )?;
                        let raw_payload = replay.payload.as_deref().unwrap_or("");
                        if base_req
                            .resource_admission
                            .response_exceeds_ssr_limit(raw_payload.len())
                            || base_req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, exact_replay_bytes)
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        let returned = match owned_broker.lock() {
                            Ok(mut b) => b.complete_return(&opened)?,
                            Err(_) => false,
                        };
                        if !returned {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            let mut denied_chunks = Vec::new();
                            let mut denied_replays = Vec::new();
                            deliver_denied_effect(
                                &mut *actor,
                                runtime_profile,
                                effect_id,
                                replay.actor,
                                replay.op,
                                replay.body,
                                "broker denied tagged query return",
                                &mut replay_steps,
                                &mut denied_chunks,
                                &mut denied_replays,
                                &mut pending_effects,
                            )?;
                            match flush_async_update_chunk(
                                output,
                                &bundle.manifest,
                                &base_req.dom_prefix,
                                &denied_chunks,
                                &denied_replays,
                                &mut report,
                            )
                            .await
                            {
                                Ok(rb) => {
                                    emitted_replay_bytes = emitted_replay_bytes.saturating_add(rb);
                                }
                                Err(err) => {
                                    report.queries_cancelled +=
                                        loop_guard.cancel_all(EffectDisposition::Cancelled);
                                    io_aborted = Some(err);
                                    break;
                                }
                            }
                            continue;
                        }
                        let encoded = encode_deliver_tagged_response(
                            effect_id,
                            replay.variant.as_deref().unwrap_or(""),
                            raw_payload,
                        );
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
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Completed);
                            match flush_async_update_chunk(
                                output,
                                &bundle.manifest,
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
                                    report.queries_cancelled +=
                                        loop_guard.cancel_all(EffectDisposition::Cancelled);
                                    io_aborted = Some(err);
                                    break;
                                }
                            }
                            pending_effects.extend(frame.effects);
                        } else if rc != ERR_RUNTIME {
                            let err_msg = format!("actor_deliver_tagged_response failed (rc={rc})");
                            let Some((err_replay, delivered_msg)) = admit_error_replay(
                                &base_req.resource_admission,
                                &base_req.dom_prefix,
                                emitted_replay_bytes,
                                effect_id,
                                replay.actor,
                                replay.op,
                                replay.body,
                                "protocol".to_owned(),
                                err_msg,
                            )?
                            else {
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "protocol", &delivered_msg);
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
                                let _ =
                                    loop_guard.transition(effect_id, EffectDisposition::Completed);
                                match flush_async_update_chunk(
                                    output,
                                    &bundle.manifest,
                                    &base_req.dom_prefix,
                                    &frame.chunks,
                                    &[err_replay],
                                    &mut report,
                                )
                                .await
                                {
                                    Ok(rb) => {
                                        emitted_replay_bytes =
                                            emitted_replay_bytes.saturating_add(rb);
                                    }
                                    Err(err) => {
                                        report.queries_cancelled +=
                                            loop_guard.cancel_all(EffectDisposition::Cancelled);
                                        io_aborted = Some(err);
                                        break;
                                    }
                                }
                                pending_effects.extend(frame.effects);
                            } else if loop_guard.transition(effect_id, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                        } else if loop_guard.transition(effect_id, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error { code, message }) => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&opened);
                        }
                        let Some((replay, delivered_msg)) = admit_error_replay(
                            &base_req.resource_admission,
                            &base_req.dom_prefix,
                            emitted_replay_bytes,
                            effect_id,
                            actor_idx,
                            operation,
                            body_json,
                            code.clone(),
                            message,
                        )?
                        else {
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        };
                        let encoded = encode_deliver_error(effect_id, &code, &delivered_msg);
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
                            let _ = loop_guard.transition(effect_id, EffectDisposition::Completed);
                            match flush_async_update_chunk(
                                output,
                                &bundle.manifest,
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
                                    report.queries_cancelled +=
                                        loop_guard.cancel_all(EffectDisposition::Cancelled);
                                    io_aborted = Some(err);
                                    break;
                                }
                            }
                            pending_effects.extend(frame.effects);
                        } else if loop_guard.transition(effect_id, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                }
            }
        }
    }

    // 7. Release any unused concurrency permit BEFORE awaiting final chunk I/O,
    //    then dispose actor & broker cleanly.
    drop(pending_permit.take());

    if let Some(err) = io_aborted {
        loop_guard.dispose_now();
        actor.dispose_now();
        return Err(err);
    }

    let final_html = format_final_chunk(bundle, &resolved_page);
    let final_len = final_html.len();
    output.write_chunk(final_html.into_bytes()).await?;
    output.flush().await?;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(final_len);

    loop_guard.dispose_now();
    actor.dispose_now();
    report.total_render_us = render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    Ok(report)
}

async fn flush_async_swap_only_chunk<O: AsyncSsrOutput + ?Sized>(
    output: &mut O,
    manifest: &WasmManifest,
    dom_prefix: &str,
    chunks: &[SsrChunk],
    report: &mut SsrStreamReport,
) -> io::Result<()> {
    if chunks.is_empty() {
        return Ok(());
    }
    let out = format_swap_only_chunk_string(manifest, dom_prefix, chunks)?;
    let out_len = out.len();
    output.write_chunk(out.into_bytes()).await?;
    output.flush().await?;
    report.update_chunks += 1;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(out_len);
    Ok(())
}

struct OptionBAsyncLoopGuard<B: BrokerEngine + Send + 'static> {
    broker: Arc<Mutex<OwnedBrokerSession<B>>>,
    active_queries: Vec<ActiveAsyncQuery>,
    queued_queries: VecDeque<QueuedAsyncQuery>,
    dispositions: BTreeMap<(usize, u32), EffectDisposition>,
    timer_slot_id: u64,
    cancel_token: SsrCancellationToken,
    cancel_waker_id: Option<u64>,
    disposed: bool,
}

impl<B: BrokerEngine + Send + 'static> OptionBAsyncLoopGuard<B> {
    fn new(broker: Arc<Mutex<OwnedBrokerSession<B>>>, cancel_token: SsrCancellationToken) -> Self {
        Self {
            broker,
            active_queries: Vec::new(),
            queued_queries: VecDeque::new(),
            dispositions: BTreeMap::new(),
            timer_slot_id: allocate_timer_slot(),
            cancel_token,
            cancel_waker_id: None,
            disposed: false,
        }
    }

    fn has_seen_effect(&self, key: (usize, u32)) -> bool {
        self.dispositions.contains_key(&key)
            || self
                .active_queries
                .iter()
                .any(|q| (q.actor_idx as usize, q.effect_id) == key)
            || self
                .queued_queries
                .iter()
                .any(|q| (q.actor_idx as usize, q.effect_id) == key)
    }

    fn transition(&mut self, key: (usize, u32), next: EffectDisposition) -> bool {
        transition_effect_disposition_for(&mut self.dispositions, key, next)
    }

    fn queue_query(&mut self, q: QueuedAsyncQuery) -> bool {
        let key = (q.actor_idx as usize, q.effect_id);
        if !self.transition(key, EffectDisposition::Queued) {
            if let Ok(mut b) = self.broker.lock() {
                let _ = b.cancel(&q.opened);
            }
            return false;
        }
        self.queued_queries.push_back(q);
        true
    }

    fn cancel_actor_pending(&mut self, owner_idx: usize) -> usize {
        let mut count = 0usize;
        let mut kept_active = Vec::with_capacity(self.active_queries.len());
        for q in self.active_queries.drain(..) {
            if q.actor_idx as usize == owner_idx {
                q.cancel.cancel();
                if let Ok(mut b) = self.broker.lock() {
                    let _ = b.cancel(&q.opened);
                }
                let _ = transition_effect_disposition_for(
                    &mut self.dispositions,
                    (owner_idx, q.effect_id),
                    EffectDisposition::Cancelled,
                );
                count += 1;
            } else {
                kept_active.push(q);
            }
        }
        self.active_queries = kept_active;

        let mut kept_queued = VecDeque::with_capacity(self.queued_queries.len());
        while let Some(q) = self.queued_queries.pop_front() {
            if q.actor_idx as usize == owner_idx {
                if let Ok(mut b) = self.broker.lock() {
                    let _ = b.cancel(&q.opened);
                }
                let _ = transition_effect_disposition_for(
                    &mut self.dispositions,
                    (owner_idx, q.effect_id),
                    EffectDisposition::Cancelled,
                );
                count += 1;
            } else {
                kept_queued.push_back(q);
            }
        }
        self.queued_queries = kept_queued;
        count
    }

    fn cancel_all(&mut self, final_disp: EffectDisposition) -> usize {
        let mut count = 0usize;
        for q in self.active_queries.drain(..) {
            q.cancel.cancel();
            if let Ok(mut b) = self.broker.lock() {
                let _ = b.cancel(&q.opened);
            }
            let _ = transition_effect_disposition_for(
                &mut self.dispositions,
                (q.actor_idx as usize, q.effect_id),
                final_disp,
            );
            count += 1;
        }
        while let Some(q) = self.queued_queries.pop_front() {
            if let Ok(mut b) = self.broker.lock() {
                let _ = b.cancel(&q.opened);
            }
            let _ = transition_effect_disposition_for(
                &mut self.dispositions,
                (q.actor_idx as usize, q.effect_id),
                final_disp,
            );
            count += 1;
        }
        count
    }

    fn dispose_now(&mut self) {
        if !self.disposed {
            self.disposed = true;
            let _ = self.cancel_all(EffectDisposition::Cancelled);
            if let Some(waker_id) = self.cancel_waker_id.take() {
                self.cancel_token.unregister_waker(waker_id);
            }
            cancel_timer_slot(self.timer_slot_id);
            if let Ok(mut b) = self.broker.lock() {
                let _ = b.dispose();
            }
        }
    }
}

impl<B: BrokerEngine + Send + 'static> Drop for OptionBAsyncLoopGuard<B> {
    fn drop(&mut self) {
        self.dispose_now();
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_page_async_option_b<O, B, T>(
    prepared: &PreparedBundle,
    req: &AsyncSsrRequest,
    broker: B,
    transport: Arc<T>,
    output: &mut O,
    render_start: Instant,
    resolved_page: crate::host::ResolvedPageOptions,
    resolved_csp: String,
) -> io::Result<SsrStreamReport>
where
    O: AsyncSsrOutput + ?Sized,
    B: BrokerEngine + Send + 'static,
    T: AsyncSsrTransport + ?Sized + 'static,
{
    let bundle = prepared.bundle();
    let base_req = &req.base;

    // 1. Initialize unified broker session + AI-06 verified relay routing table.
    let mut broker_sess = OwnedBrokerSession::initialize_from_encoded(
        broker,
        prepared.broker_init_bytes(),
        prepared.broker_check_plan_bytes(),
        bundle.manifest.actor_count,
    )?;
    if let Some(relay_bytes) = prepared.broker_init_relays_bytes() {
        broker_sess.init_relays(relay_bytes)?;
    } else if bundle.manifest.actor_isolation == Some(ActorIsolationMode::PerActor) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ACTOR_ISOLATION_MISMATCH: per_actor mode requires manifest.relays",
        ));
    }
    let owned_broker = Arc::new(Mutex::new(broker_sess));
    let mut loop_guard =
        OptionBAsyncLoopGuard::new(Arc::clone(&owned_broker), req.cancellation.clone());

    // 2. Instantiate fresh per-actor isolated runtime pool (`aInst[0..N-1]`).
    let mut pool = OptionBActorPool::instantiate(
        bundle,
        &resolved_page,
        &base_req.dom_prefix,
        prepared.relay_meta(),
    )?;

    // 2b. Admit mandatory per-actor replay `<script>` framing BEFORE mounting
    //     or writing the first irreversible shell chunk (Finding 5).
    let base_replay_bytes =
        base_per_actor_replay_framing_bytes(&base_req.dom_prefix, pool.actors.len())?;
    if base_req
        .resource_admission
        .replay_would_exceed_limit(0, base_replay_bytes)
    {
        loop_guard.dispose_now();
        pool.dispose_all();
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "SSR_REPLAY_BUDGET_EXCEEDED: mandatory per-actor replay framing ({base_replay_bytes} bytes) exceeds max_ssr_replay_bytes ({})",
                base_req
                    .resource_admission
                    .max_ssr_replay_bytes
                    .unwrap_or(0)
            ),
        ));
    }

    let runtime_profile: RuntimeValueProfile = prepared.runtime_profile();
    let (initial_chunks, mut pending_effects) =
        pool.mount_all_ssr(&bundle.manifest, runtime_profile)?;

    let mut report = SsrStreamReport::default();

    // 3. Flush Chunk 1 static layout skeleton immediately BEFORE awaiting any query I/O (`P2`).
    let shell_html = format_shell_chunk(
        bundle,
        base_req,
        &resolved_page,
        &resolved_csp,
        &initial_chunks,
    )?;
    let shell_len = shell_html.len();
    report.shell_prep_us = render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    output.write_chunk(shell_html.into_bytes()).await?;
    output.flush().await?;
    report.time_to_first_flush_us =
        render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(shell_len);

    // 4. Async event loop driving concurrent per-actor queries & B06 relay pump.
    let clamped_deadline_ms = base_req.ssr_deadline_ms.min(MAX_SSR_DEADLINE_MS);
    let render_deadline = Instant::now()
        .checked_add(Duration::from_millis(clamped_deadline_ms))
        .unwrap_or_else(Instant::now);

    let max_concurrency = req.max_concurrency.max(1);
    let mut replay_steps: usize = 0;
    let mut emitted_replay_bytes: usize = base_replay_bytes;
    let mut pending_permit: Option<SsrConcurrencyPermit> = None;
    let mut io_aborted: Option<io::Error> = None;

    let context_valid = || {
        base_req
            .context_validator
            .as_ref()
            .is_none_or(|validator| validator())
    };

    loop {
        if req.cancellation.is_cancelled() || !context_valid() {
            report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
            break;
        }

        let mut sync_chunks: Vec<SsrChunk> = Vec::new();
        if !pending_effects.is_empty() {
            let mut broker_ops = LockedBrokerRelayOps {
                broker: &owned_broker,
            };
            pool.begin_relay_drain(&mut broker_ops);
        }
        while let Some(popped) = pending_effects.pop_next() {
            match popped {
                PoppedPendingEffect::B06Transaction {
                    writer_idx,
                    tx_id,
                    writes,
                } => {
                    if pool.faulted.get(writer_idx).copied().unwrap_or(true) {
                        continue;
                    }
                    let mut newly_faulted: Vec<usize> = Vec::new();
                    let mut broker_ops = LockedBrokerRelayOps {
                        broker: &owned_broker,
                    };
                    pool.pump_b06_store_write_batch(
                        &bundle.manifest,
                        runtime_profile,
                        &base_req.resource_admission,
                        ReplayAccountingMode::StreamingScripts,
                        writer_idx,
                        tx_id,
                        writes,
                        &mut broker_ops,
                        |r| newly_faulted.push(r),
                        &mut replay_steps,
                        &mut emitted_replay_bytes,
                        &mut report,
                        &mut sync_chunks,
                        &mut pending_effects,
                    )?;
                    for faulted_actor in newly_faulted {
                        report.queries_cancelled += loop_guard.cancel_actor_pending(faulted_actor);
                    }
                }
                PoppedPendingEffect::Other { owner_idx, effect } => {
                    if pool.faulted.get(owner_idx).copied().unwrap_or(true) {
                        continue;
                    }
                    let actor_idx = owner_idx as u32;
                    match effect {
                        EffectIntent::Cancel { effect_id } => {
                            let key = (owner_idx, effect_id);
                            if let Some(pos) = loop_guard
                                .active_queries
                                .iter()
                                .position(|q| (q.actor_idx as usize, q.effect_id) == key)
                            {
                                let q = loop_guard.active_queries.remove(pos);
                                q.cancel.cancel();
                                if let Ok(mut b) = owned_broker.lock() {
                                    let _ = b.cancel(&q.opened);
                                }
                                let _ = loop_guard.transition(key, EffectDisposition::Cancelled);
                                report.queries_cancelled += 1;
                            }
                            if let Some(pos) = loop_guard
                                .queued_queries
                                .iter()
                                .position(|q| (q.actor_idx as usize, q.effect_id) == key)
                                && let Some(q) = loop_guard.queued_queries.remove(pos)
                            {
                                if let Ok(mut b) = owned_broker.lock() {
                                    let _ = b.cancel(&q.opened);
                                }
                                let _ = loop_guard.transition(key, EffectDisposition::Cancelled);
                                report.queries_cancelled += 1;
                            }
                        }
                        EffectIntent::Timer { .. } => {
                            if verified_classify_ssr_effect(SsrOpKind::Timer)
                                == SsrEffectDecision::Defer
                            {
                                report.timers_deferred += 1;
                            }
                        }
                        EffectIntent::RelayInvalidate { .. }
                        | EffectIntent::RelayStoreWrite { .. } => {
                            // RelayInvalidate is safely deferred during read-only SSR;
                            // RelayStoreWrite is always delivered via `PoppedPendingEffect::B06Transaction`.
                        }
                        EffectIntent::Fetch {
                            effect_id,
                            actor_idx: _,
                            op_kind,
                            operation,
                            body_json,
                        } => {
                            if replay_steps >= MAX_SSR_REPLAY_STEPS_CRATE {
                                break;
                            }
                            let key = (owner_idx, effect_id);
                            if let Some(host_op) = bundle.manifest.host_ops.get(&operation) {
                                if host_op.adapter == "history_watch" {
                                    if !matches!(op_kind, OP_STREAM | OP_QUERY)
                                        || !is_actor_host_op_authorized(
                                            bundle, actor_idx, &operation,
                                        )
                                    {
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        if !pool.deliver_denied_for_actor(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &base_req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "unauthorized or invalid history_watch host operation",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )? {
                                            let mut broker_ops = LockedBrokerRelayOps {
                                                broker: &owned_broker,
                                            };
                                            pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                            report.queries_cancelled +=
                                                loop_guard.cancel_actor_pending(owner_idx);
                                        }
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
                                    let replay = ReplayEntry {
                                        effect_id,
                                        actor: actor_idx,
                                        op: operation,
                                        body: body_json,
                                        kind: "ok",
                                        variant: None,
                                        payload: Some(payload_str),
                                        code: None,
                                        message: None,
                                    };
                                    let exact_delta = pool.per_actor_entry_delta_bytes(
                                        owner_idx,
                                        &replay,
                                        ReplayAccountingMode::StreamingScripts,
                                    )?;
                                    if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps)
                                        || base_req.resource_admission.replay_would_exceed_limit(
                                            emitted_replay_bytes,
                                            exact_delta,
                                        )
                                    {
                                        report.host_ops_deferred += 1;
                                        continue;
                                    }
                                    let encoded = encode_deliver_response(
                                        effect_id,
                                        replay.payload.as_deref().unwrap_or(""),
                                    );
                                    let (rc, out) =
                                        pool.actors[owner_idx].deliver_response(&encoded);
                                    if rc == 0 {
                                        let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode host-op WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                        validate_actor_chunks_attribution(
                                            &bundle.manifest,
                                            owner_idx,
                                            &frame.chunks,
                                        )?;
                                        replay_steps += 1;
                                        report.host_ops_fulfilled += 1;
                                        sync_chunks.extend(frame.chunks);
                                        pool.record_replay_entry(
                                            owner_idx,
                                            replay,
                                            ReplayAccountingMode::StreamingScripts,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                        )?;
                                        for eff in frame.effects {
                                            pending_effects.push_back(owner_idx, eff);
                                        }
                                    }
                                    continue;
                                }
                                if host_op.adapter == "session_info" {
                                    if classify_wire_op_kind(op_kind)
                                        != Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery))
                                        || !is_actor_host_op_authorized(
                                            bundle, actor_idx, &operation,
                                        )
                                    {
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        if !pool.deliver_denied_for_actor(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &base_req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "unauthorized or invalid session_info host operation",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )? {
                                            let mut broker_ops = LockedBrokerRelayOps {
                                                broker: &owned_broker,
                                            };
                                            pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                            report.queries_cancelled +=
                                                loop_guard.cancel_actor_pending(owner_idx);
                                        }
                                        continue;
                                    }
                                    let viewer = base_req
                                        .host
                                        .as_ref()
                                        .and_then(|h| h.viewer_json.clone())
                                        .or_else(|| transport.current_viewer());
                                    if let Some(viewer_json) = viewer {
                                        let replay = ReplayEntry {
                                            effect_id,
                                            actor: actor_idx,
                                            op: operation,
                                            body: body_json,
                                            kind: "ok",
                                            variant: None,
                                            payload: Some(viewer_json),
                                            code: None,
                                            message: None,
                                        };
                                        let exact_delta = pool.per_actor_entry_delta_bytes(
                                            owner_idx,
                                            &replay,
                                            ReplayAccountingMode::StreamingScripts,
                                        )?;
                                        if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps)
                                            || base_req
                                                .resource_admission
                                                .replay_would_exceed_limit(
                                                    emitted_replay_bytes,
                                                    exact_delta,
                                                )
                                        {
                                            report.host_ops_deferred += 1;
                                            continue;
                                        }
                                        let encoded = encode_deliver_response(
                                            effect_id,
                                            replay.payload.as_deref().unwrap_or(""),
                                        );
                                        let (rc, out) =
                                            pool.actors[owner_idx].deliver_response(&encoded);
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
                                            validate_actor_chunks_attribution(
                                                &bundle.manifest,
                                                owner_idx,
                                                &frame.chunks,
                                            )?;
                                            replay_steps += 1;
                                            report.host_ops_fulfilled += 1;
                                            sync_chunks.extend(frame.chunks);
                                            pool.record_replay_entry(
                                                owner_idx,
                                                replay,
                                                ReplayAccountingMode::StreamingScripts,
                                                &mut emitted_replay_bytes,
                                                &mut report,
                                            )?;
                                            for eff in frame.effects {
                                                pending_effects.push_back(owner_idx, eff);
                                            }
                                        }
                                    } else {
                                        report.host_ops_deferred += 1;
                                    }
                                    continue;
                                }
                                if is_ssr_deferred_host_adapter(&host_op.adapter)
                                    && verified_classify_ssr_effect(SsrOpKind::BrowserHostOp)
                                        == SsrEffectDecision::Defer
                                {
                                    report.host_ops_deferred += 1;
                                    continue;
                                }
                            }

                            let is_host_viewer_op = base_req
                                .host
                                .as_ref()
                                .is_some_and(|h| h.viewer_operations.contains(&operation));
                            if is_host_viewer_op
                                && classify_wire_op_kind(op_kind)
                                    == Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery))
                            {
                                let actor_id = owner_idx.saturating_add(1);
                                let authorized_query_route = find_actor_grant(
                                    bundle, actor_id, &operation,
                                )
                                .and_then(|(grant, _declared_slot, _approved_slot, route_slot)| {
                                    let route = bundle.manifest.routes.get(route_slot)?;
                                    let valid_grant = route_slot == grant.plan
                                        && route.slot == route_slot
                                        && grant.kind == 0
                                        && grant.actor == actor_id
                                        && route.kind == "query";
                                    if !valid_grant {
                                        return None;
                                    }
                                    let trust =
                                        find_approved_trust(&bundle.manifest, route, &operation);
                                    if !matches!(
                                        trust,
                                        None | Some(
                                            "direct_broker" | "trusted_host" | "confined_wasm"
                                        )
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
                                        let replay = ReplayEntry {
                                            effect_id,
                                            actor: actor_idx,
                                            op: operation,
                                            body: body_json,
                                            kind: "ok",
                                            variant: None,
                                            payload: Some(viewer_json),
                                            code: None,
                                            message: None,
                                        };
                                        let exact_delta = pool.per_actor_entry_delta_bytes(
                                            owner_idx,
                                            &replay,
                                            ReplayAccountingMode::StreamingScripts,
                                        )?;
                                        if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps)
                                            || base_req
                                                .resource_admission
                                                .replay_would_exceed_limit(
                                                    emitted_replay_bytes,
                                                    exact_delta,
                                                )
                                        {
                                            report.host_ops_deferred += 1;
                                            continue;
                                        }
                                        let encoded = encode_deliver_response(
                                            effect_id,
                                            replay.payload.as_deref().unwrap_or(""),
                                        );
                                        let (rc, out) =
                                            pool.actors[owner_idx].deliver_response(&encoded);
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
                                            validate_actor_chunks_attribution(
                                                &bundle.manifest,
                                                owner_idx,
                                                &frame.chunks,
                                            )?;
                                            replay_steps += 1;
                                            report.host_ops_fulfilled += 1;
                                            sync_chunks.extend(frame.chunks);
                                            pool.record_replay_entry(
                                                owner_idx,
                                                replay,
                                                ReplayAccountingMode::StreamingScripts,
                                                &mut emitted_replay_bytes,
                                                &mut report,
                                            )?;
                                            for eff in frame.effects {
                                                pending_effects.push_back(owner_idx, eff);
                                            }
                                        }
                                        continue;
                                    }
                                }
                            }

                            match classify_wire_op_kind(op_kind) {
                                Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery)) => {}
                                Some((SsrOpKind::Mutation, SsrEffectDecision::Defer)) => {
                                    report.mutations_deferred += 1;
                                    continue;
                                }
                                Some((SsrOpKind::Stream, SsrEffectDecision::Defer)) => {
                                    report.streams_deferred += 1;
                                    continue;
                                }
                                _ => {
                                    let _ = loop_guard.transition(key, EffectDisposition::Denied);
                                    report.queries_denied += 1;
                                    if !pool.deliver_denied_for_actor(
                                        &bundle.manifest,
                                        runtime_profile,
                                        &base_req.resource_admission,
                                        owner_idx,
                                        effect_id,
                                        operation,
                                        body_json,
                                        "unsupported effect op_kind denied during SSR",
                                        &mut replay_steps,
                                        &mut emitted_replay_bytes,
                                        &mut report,
                                        &mut sync_chunks,
                                        &mut pending_effects,
                                    )? {
                                        let mut broker_ops = LockedBrokerRelayOps {
                                            broker: &owned_broker,
                                        };
                                        pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                        report.queries_cancelled +=
                                            loop_guard.cancel_actor_pending(owner_idx);
                                    }
                                    continue;
                                }
                            }

                            if loop_guard.has_seen_effect(key) {
                                report.queries_denied += 1;
                                continue;
                            }

                            let actor_id = owner_idx.saturating_add(1);
                            let Some((grant, declared_slot, approved_slot, route_slot)) =
                                find_actor_grant(bundle, actor_id, &operation)
                            else {
                                let _ = loop_guard.transition(key, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                if !pool.deliver_denied_for_actor(
                                    &bundle.manifest,
                                    runtime_profile,
                                    &base_req.resource_admission,
                                    owner_idx,
                                    effect_id,
                                    operation,
                                    body_json,
                                    "missing actor grant for SSR query",
                                    &mut replay_steps,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                    &mut sync_chunks,
                                    &mut pending_effects,
                                )? {
                                    let mut broker_ops = LockedBrokerRelayOps {
                                        broker: &owned_broker,
                                    };
                                    pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                    report.queries_cancelled +=
                                        loop_guard.cancel_actor_pending(owner_idx);
                                }
                                continue;
                            };
                            let Some(route) = bundle.manifest.routes.get(route_slot) else {
                                let _ = loop_guard.transition(key, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                if !pool.deliver_denied_for_actor(
                                    &bundle.manifest,
                                    runtime_profile,
                                    &base_req.resource_admission,
                                    owner_idx,
                                    effect_id,
                                    operation,
                                    body_json,
                                    "missing manifest route for SSR query",
                                    &mut replay_steps,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                    &mut sync_chunks,
                                    &mut pending_effects,
                                )? {
                                    let mut broker_ops = LockedBrokerRelayOps {
                                        broker: &owned_broker,
                                    };
                                    pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                    report.queries_cancelled +=
                                        loop_guard.cancel_actor_pending(owner_idx);
                                }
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
                                let _ = loop_guard.transition(key, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                if !pool.deliver_denied_for_actor(
                                    &bundle.manifest,
                                    runtime_profile,
                                    &base_req.resource_admission,
                                    owner_idx,
                                    effect_id,
                                    operation,
                                    body_json,
                                    "invalid query route or grant metadata",
                                    &mut replay_steps,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                    &mut sync_chunks,
                                    &mut pending_effects,
                                )? {
                                    let mut broker_ops = LockedBrokerRelayOps {
                                        broker: &owned_broker,
                                    };
                                    pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                    report.queries_cancelled +=
                                        loop_guard.cancel_actor_pending(owner_idx);
                                }
                                continue;
                            }

                            let approved_cap =
                                find_approved_cap(&bundle.manifest, route, &operation);
                            let approved_trust = approved_cap.map(|c| c.trust.as_str());
                            match approved_trust {
                                Some("confined_adapter") => {
                                    let _ = loop_guard.transition(key, EffectDisposition::Denied);
                                    report.queries_denied += 1;
                                    if !pool.deliver_denied_for_actor(
                                        &bundle.manifest,
                                        runtime_profile,
                                        &base_req.resource_admission,
                                        owner_idx,
                                        effect_id,
                                        operation,
                                        body_json,
                                        "confined_adapter trust is not supported on WASM/SSR",
                                        &mut replay_steps,
                                        &mut emitted_replay_bytes,
                                        &mut report,
                                        &mut sync_chunks,
                                        &mut pending_effects,
                                    )? {
                                        let mut broker_ops = LockedBrokerRelayOps {
                                            broker: &owned_broker,
                                        };
                                        pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                        report.queries_cancelled +=
                                            loop_guard.cancel_actor_pending(owner_idx);
                                    }
                                    continue;
                                }
                                Some("direct_broker" | "trusted_host" | "confined_wasm") | None => {
                                }
                                Some(_) => {
                                    let _ = loop_guard.transition(key, EffectDisposition::Denied);
                                    report.queries_denied += 1;
                                    if !pool.deliver_denied_for_actor(
                                        &bundle.manifest,
                                        runtime_profile,
                                        &base_req.resource_admission,
                                        owner_idx,
                                        effect_id,
                                        operation,
                                        body_json,
                                        "unsupported capability trust mode denied",
                                        &mut replay_steps,
                                        &mut emitted_replay_bytes,
                                        &mut report,
                                        &mut sync_chunks,
                                        &mut pending_effects,
                                    )? {
                                        let mut broker_ops = LockedBrokerRelayOps {
                                            broker: &owned_broker,
                                        };
                                        pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                        report.queries_cancelled +=
                                            loop_guard.cancel_actor_pending(owner_idx);
                                    }
                                    continue;
                                }
                            }

                            if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                let _ = loop_guard.transition(key, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }

                            if route.ndjson || route.stream_limits.is_some() {
                                let _ = loop_guard.transition(key, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }

                            let binding_opt = resolve_binding_name(
                                &bundle.manifest,
                                route,
                                approved_cap,
                                &operation,
                            );
                            let binding_name = binding_opt.unwrap_or(operation.as_str()).to_owned();

                            let admission_req = SsrResourceAdmissionRequest {
                                operation: operation.clone(),
                                binding: binding_name.clone(),
                                route_response_bytes: route_response_limit(route),
                                current_replay_bytes: emitted_replay_bytes,
                                active_queries: loop_guard.active_queries.len()
                                    + loop_guard.queued_queries.len(),
                            };
                            if !base_req.resource_admission.admits_operation(&admission_req) {
                                let _ = loop_guard.transition(key, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }

                            if Instant::now() >= render_deadline {
                                let _ = loop_guard.transition(key, EffectDisposition::TimedOut);
                                report.queries_timed_out += 1;
                                continue;
                            }
                            if loop_guard.active_queries.len() + loop_guard.queued_queries.len()
                                >= MAX_SSR_REPLAY_STEPS_CRATE
                            {
                                let _ = loop_guard.transition(key, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }

                            match approved_trust {
                                Some("trusted_host") => {
                                    let cap_opt: Option<Arc<dyn AsyncSsrTrustedCapability>> = req
                                        .async_capabilities
                                        .as_ref()
                                        .and_then(|reg| {
                                            reg.lookup_trusted_for_contract(
                                                approved_cap,
                                                route,
                                                &operation,
                                            )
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
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Deferred);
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
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        if !pool.deliver_denied_for_actor(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &base_req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "broker denied trusted_host capability call",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )? {
                                            let mut broker_ops = LockedBrokerRelayOps {
                                                broker: &owned_broker,
                                            };
                                            pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                            report.queries_cancelled +=
                                                loop_guard.cancel_actor_pending(owner_idx);
                                        }
                                        continue;
                                    };

                                    let actor_name = resolve_actor_name(
                                        bundle,
                                        actor_idx,
                                        &operation,
                                        approved_cap,
                                    );
                                    let work = AsyncQueryWork::TrustedHost {
                                        capability,
                                        operation: operation.clone(),
                                        binding: binding_name,
                                        export_id: route.export.clone(),
                                        source_digest: approved_cap
                                            .and_then(|c| c.source_digest.clone()),
                                        binding_digest: approved_cap
                                            .and_then(|c| c.binding_digest.clone()),
                                        plan_digest: route.plan_digest.clone(),
                                        actor_name,
                                        arg_json: body_json.clone(),
                                        route: route.clone(),
                                    };
                                    let _ = loop_guard.queue_query(QueuedAsyncQuery {
                                        effect_id,
                                        actor_idx,
                                        operation,
                                        body_json,
                                        max_response_bytes: route_response_limit(route),
                                        opened,
                                        work,
                                    });
                                }
                                Some("confined_wasm") => {
                                    let factory = req
                                        .async_capabilities
                                        .as_ref()
                                        .and_then(|reg| reg.lookup_wasm(binding_opt, &operation))
                                        .or_else(|| {
                                            base_req.capabilities.as_ref().and_then(|reg| {
                                                reg.lookup_wasm(binding_opt, &operation)
                                            })
                                        });
                                    let Some(factory) = factory else {
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Deferred);
                                        report.queries_deferred += 1;
                                        continue;
                                    };
                                    let Some(cap_entry) = approved_cap else {
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        if !pool.deliver_denied_for_actor(
                                    &bundle.manifest,
                                    runtime_profile,
                                    &base_req.resource_admission,
                                    owner_idx,
                                    effect_id,
                                    operation,
                                    body_json,
                                    "missing approved manifest capability entry for confined_wasm",
                                    &mut replay_steps,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                    &mut sync_chunks,
                                    &mut pending_effects,
                                )? {
                                    let mut broker_ops = LockedBrokerRelayOps {
                                        broker: &owned_broker,
                                    };
                                    pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                    report.queries_cancelled +=
                                        loop_guard.cancel_actor_pending(owner_idx);
                                }
                                        continue;
                                    };
                                    if let Err(pin_err) =
                                        validate_wasm_cap_pins(cap_entry, factory.as_ref())
                                    {
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        if !pool.deliver_denied_for_actor(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &base_req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            &pin_err,
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )? {
                                            let mut broker_ops = LockedBrokerRelayOps {
                                                broker: &owned_broker,
                                            };
                                            pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                            report.queries_cancelled +=
                                                loop_guard.cancel_actor_pending(owner_idx);
                                        }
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
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        if !pool.deliver_denied_for_actor(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &base_req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "broker denied confined_wasm capability call",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )? {
                                            let mut broker_ops = LockedBrokerRelayOps {
                                                broker: &owned_broker,
                                            };
                                            pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                            report.queries_cancelled +=
                                                loop_guard.cancel_actor_pending(owner_idx);
                                        }
                                        continue;
                                    };
                                    let work = AsyncQueryWork::ConfinedWasm {
                                        factory,
                                        operation: operation.clone(),
                                        binding: binding_name,
                                        arg_json: body_json.clone(),
                                        route: route.clone(),
                                    };
                                    let _ = loop_guard.queue_query(QueuedAsyncQuery {
                                        effect_id,
                                        actor_idx,
                                        operation,
                                        body_json,
                                        max_response_bytes: route_response_limit(route),
                                        opened,
                                        work,
                                    });
                                }
                                Some("direct_broker") | None => {
                                    if route.local_only {
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Deferred);
                                        report.queries_deferred += 1;
                                        continue;
                                    }
                                    if route.credential_headers.is_empty()
                                        && transport.defers_all_queries()
                                    {
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Deferred);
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
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        if !pool.deliver_denied_for_actor(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &base_req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "broker denied query open_call",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )? {
                                            let mut broker_ops = LockedBrokerRelayOps {
                                                broker: &owned_broker,
                                            };
                                            pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                            report.queries_cancelled +=
                                                loop_guard.cancel_actor_pending(owner_idx);
                                        }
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
                                        Err((err_code, err_msg)) => {
                                            if let Ok(mut b) = owned_broker.lock() {
                                                let _ = b.cancel(&opened);
                                            }
                                            if err_code == "denied" {
                                                let _ = loop_guard
                                                    .transition(key, EffectDisposition::Denied);
                                                report.queries_denied += 1;
                                            } else {
                                                let _ = loop_guard
                                                    .transition(key, EffectDisposition::Failed);
                                                report.queries_failed += 1;
                                            }
                                            if !pool.deliver_error_for_actor(
                                                &bundle.manifest,
                                                runtime_profile,
                                                &base_req.resource_admission,
                                                owner_idx,
                                                effect_id,
                                                operation,
                                                body_json,
                                                err_code,
                                                &err_msg,
                                                &mut replay_steps,
                                                &mut emitted_replay_bytes,
                                                &mut report,
                                                &mut sync_chunks,
                                                &mut pending_effects,
                                            )? {
                                                let mut broker_ops = LockedBrokerRelayOps {
                                                    broker: &owned_broker,
                                                };
                                                pool.retire_faulted_actor(
                                                    owner_idx,
                                                    &mut broker_ops,
                                                );
                                                report.queries_cancelled +=
                                                    loop_guard.cancel_actor_pending(owner_idx);
                                            }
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
                                        let _ =
                                            loop_guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        if !pool.deliver_denied_for_actor(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &base_req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "broker denied query issue",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )? {
                                            let mut broker_ops = LockedBrokerRelayOps {
                                                broker: &owned_broker,
                                            };
                                            pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                            report.queries_cancelled +=
                                                loop_guard.cancel_actor_pending(owner_idx);
                                        }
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
                                    let _ = loop_guard.queue_query(QueuedAsyncQuery {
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
            }
        }

        if !sync_chunks.is_empty()
            && let Err(err) = flush_async_swap_only_chunk(
                output,
                &bundle.manifest,
                &base_req.dom_prefix,
                &sync_chunks,
                &mut report,
            )
            .await
        {
            report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
            io_aborted = Some(err);
            break;
        }

        if replay_steps >= MAX_SSR_REPLAY_STEPS_CRATE {
            report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
            break;
        }

        while loop_guard.active_queries.len() < max_concurrency {
            let Some(q) = loop_guard.queued_queries.pop_front() else {
                break;
            };
            let key = (q.actor_idx as usize, q.effect_id);
            if pool
                .faulted
                .get(q.actor_idx as usize)
                .copied()
                .unwrap_or(true)
            {
                if let Ok(mut b) = owned_broker.lock() {
                    let _ = b.cancel(&q.opened);
                }
                let _ = loop_guard.transition(key, EffectDisposition::Cancelled);
                report.queries_cancelled += 1;
                continue;
            }
            let Some(rem) = render_deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                if let Ok(mut b) = owned_broker.lock() {
                    let _ = b.cancel(&q.opened);
                }
                let _ = loop_guard.transition(key, EffectDisposition::TimedOut);
                report.queries_timed_out += 1;
                continue;
            };

            let permit = if let Some(p) = pending_permit.take() {
                Some(p)
            } else if let Some(limiter) = &req.global_limiter {
                match limiter.try_acquire() {
                    Some(p) => Some(p),
                    None => {
                        loop_guard.queued_queries.push_front(q);
                        break;
                    }
                }
            } else {
                None
            };

            if !loop_guard.transition(key, EffectDisposition::InFlight) {
                if let Ok(mut b) = owned_broker.lock() {
                    let _ = b.cancel(&q.opened);
                }
                continue;
            }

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
            loop_guard.active_queries.push(ActiveAsyncQuery {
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
            report.max_observed_concurrency = report
                .max_observed_concurrency
                .max(loop_guard.active_queries.len());
        }

        if loop_guard.active_queries.is_empty() && loop_guard.queued_queries.is_empty() {
            if !pending_effects.is_empty() {
                continue;
            }
            break;
        }

        let need_global_permit = loop_guard.active_queries.len() < max_concurrency
            && !loop_guard.queued_queries.is_empty()
            && pending_permit.is_none()
            && req.global_limiter.is_some();
        let mut permit_fut = need_global_permit
            .then(|| {
                req.global_limiter
                    .as_ref()
                    .map(|l| l.acquire_async(req.cancellation.clone()))
            })
            .flatten();

        let timer_slot_id = loop_guard.timer_slot_id;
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

            let mut nearest_deadline = render_deadline;
            for (idx, q) in loop_guard.active_queries.iter().enumerate() {
                if now >= q.deadline {
                    return Poll::Ready(DriverEvent::QueryTimedOut(idx));
                }
                if q.deadline < nearest_deadline {
                    nearest_deadline = q.deadline;
                }
            }

            for (idx, q) in loop_guard.active_queries.iter_mut().enumerate() {
                if let Poll::Ready(outcome) = q.fut.as_mut().poll(cx) {
                    return Poll::Ready(DriverEvent::QueryCompleted(idx, outcome));
                }
            }

            if let Some(pf) = permit_fut.as_mut()
                && let Poll::Ready(maybe_permit) = Pin::new(pf).poll(cx)
            {
                return match maybe_permit {
                    Some(permit) => Poll::Ready(DriverEvent::PermitAvailable(permit)),
                    None => Poll::Ready(DriverEvent::Cancelled),
                };
            }

            loop_guard.cancel_waker_id = req
                .cancellation
                .register_waker_id(loop_guard.cancel_waker_id, cx.waker());
            schedule_deadline_wake_slot(timer_slot_id, nearest_deadline, cx.waker());
            Poll::Pending
        })
        .await;
        drop(permit_fut);

        match event {
            DriverEvent::PermitAvailable(permit) => {
                pending_permit = Some(permit);
                continue;
            }
            DriverEvent::Cancelled | DriverEvent::ContextInvalidated => {
                report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
                break;
            }
            DriverEvent::RenderDeadlineExpired => {
                report.queries_timed_out += loop_guard.cancel_all(EffectDisposition::TimedOut);
                break;
            }
            DriverEvent::QueryTimedOut(idx) => {
                let entry = loop_guard.active_queries.remove(idx);
                entry.cancel.cancel();
                if let Ok(mut b) = owned_broker.lock() {
                    let _ = b.cancel(&entry.opened);
                }
                let _ = loop_guard.transition(
                    (entry.actor_idx as usize, entry.effect_id),
                    EffectDisposition::TimedOut,
                );
                report.queries_timed_out += 1;
            }
            DriverEvent::QueryCompleted(idx, outcome) => {
                let ActiveAsyncQuery {
                    effect_id,
                    actor_idx,
                    operation,
                    body_json,
                    max_response_bytes,
                    raw_response_budget_enforced,
                    deadline: _,
                    opened,
                    cancel: _,
                    _permit,
                    fut,
                } = loop_guard.active_queries.remove(idx);
                drop(_permit);
                drop(fut);
                let owner_idx = actor_idx as usize;
                let key = (owner_idx, effect_id);
                if pool.faulted.get(owner_idx).copied().unwrap_or(true) {
                    if let Ok(mut b) = owned_broker.lock() {
                        let _ = b.cancel(&opened);
                    }
                    let _ = loop_guard.transition(key, EffectDisposition::Cancelled);
                    report.queries_cancelled += 1;
                    continue;
                }
                if replay_steps >= MAX_SSR_REPLAY_STEPS_CRATE {
                    if let Ok(mut b) = owned_broker.lock() {
                        let _ = b.cancel(&opened);
                    }
                    let _ = loop_guard.transition(key, EffectDisposition::Cancelled);
                    report.queries_cancelled += 1;
                    report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
                    break;
                }
                match outcome {
                    AsyncQueryOutcome::TimedOut => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&opened);
                        }
                        let _ = loop_guard.transition(key, EffectDisposition::TimedOut);
                        report.queries_timed_out += 1;
                    }
                    AsyncQueryOutcome::Cancelled => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&opened);
                        }
                        let _ = loop_guard.transition(key, EffectDisposition::Cancelled);
                        report.queries_cancelled += 1;
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Defer) => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&opened);
                        }
                        let _ = loop_guard.transition(key, EffectDisposition::Deferred);
                        report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                        report.queries_deferred += 1;
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::OkJson(json_payload)) => {
                        if !raw_response_budget_enforced
                            && let Some(limit) = max_response_bytes
                            && json_payload.len() > limit
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                                continue;
                            }
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                json_payload.len(),
                                limit
                            );
                            let has_existing_entries =
                                !pool.per_actor_replay[owner_idx].entries.is_empty();
                            let Some((replay, delivered_msg)) = admit_per_actor_error_replay(
                                &base_req.resource_admission,
                                has_existing_entries,
                                emitted_replay_bytes,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "budget".to_owned(),
                                err_msg,
                            )?
                            else {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "budget", &delivered_msg);
                            let (erc, eout) = pool.actors[owner_idx].deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode budget-error WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                                validate_actor_chunks_attribution(
                                    &bundle.manifest,
                                    owner_idx,
                                    &frame.chunks,
                                )?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let _ = loop_guard.transition(key, EffectDisposition::Completed);
                                pool.record_replay_entry(
                                    owner_idx,
                                    replay,
                                    ReplayAccountingMode::StreamingScripts,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                )?;
                                if let Err(err) = flush_async_swap_only_chunk(
                                    output,
                                    &bundle.manifest,
                                    &base_req.dom_prefix,
                                    &frame.chunks,
                                    &mut report,
                                )
                                .await
                                {
                                    report.queries_cancelled +=
                                        loop_guard.cancel_all(EffectDisposition::Cancelled);
                                    io_aborted = Some(err);
                                    break;
                                }
                                for eff in frame.effects {
                                    pending_effects.push_back(owner_idx, eff);
                                }
                            } else if loop_guard.transition(key, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                            continue;
                        }
                        let replay = ReplayEntry {
                            effect_id,
                            actor: actor_idx,
                            op: operation,
                            body: body_json,
                            kind: "ok",
                            variant: None,
                            payload: Some(json_payload),
                            code: None,
                            message: None,
                        };
                        let exact_replay_bytes = pool.per_actor_entry_delta_bytes(
                            owner_idx,
                            &replay,
                            ReplayAccountingMode::StreamingScripts,
                        )?;
                        let raw_payload = replay.payload.as_deref().unwrap_or("");
                        if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps)
                            || base_req
                                .resource_admission
                                .response_exceeds_ssr_limit(raw_payload.len())
                            || base_req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, exact_replay_bytes)
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let _ = loop_guard.transition(key, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        let returned = match owned_broker.lock() {
                            Ok(mut b) => b.complete_return(&opened)?,
                            Err(_) => false,
                        };
                        if !returned {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let _ = loop_guard.transition(key, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            let mut denied_chunks = Vec::new();
                            if !pool.deliver_denied_for_actor(
                                &bundle.manifest,
                                runtime_profile,
                                &base_req.resource_admission,
                                owner_idx,
                                effect_id,
                                replay.op,
                                replay.body,
                                "broker denied query return",
                                &mut replay_steps,
                                &mut emitted_replay_bytes,
                                &mut report,
                                &mut denied_chunks,
                                &mut pending_effects,
                            )? {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                            }
                            if let Err(err) = flush_async_swap_only_chunk(
                                output,
                                &bundle.manifest,
                                &base_req.dom_prefix,
                                &denied_chunks,
                                &mut report,
                            )
                            .await
                            {
                                report.queries_cancelled +=
                                    loop_guard.cancel_all(EffectDisposition::Cancelled);
                                io_aborted = Some(err);
                                break;
                            }
                            continue;
                        }
                        let encoded = encode_deliver_response(effect_id, raw_payload);
                        let (rc, out) = pool.actors[owner_idx].deliver_response(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            validate_actor_chunks_attribution(
                                &bundle.manifest,
                                owner_idx,
                                &frame.chunks,
                            )?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            let _ = loop_guard.transition(key, EffectDisposition::Completed);
                            pool.record_replay_entry(
                                owner_idx,
                                replay,
                                ReplayAccountingMode::StreamingScripts,
                                &mut emitted_replay_bytes,
                                &mut report,
                            )?;
                            if let Err(err) = flush_async_swap_only_chunk(
                                output,
                                &bundle.manifest,
                                &base_req.dom_prefix,
                                &frame.chunks,
                                &mut report,
                            )
                            .await
                            {
                                report.queries_cancelled +=
                                    loop_guard.cancel_all(EffectDisposition::Cancelled);
                                io_aborted = Some(err);
                                break;
                            }
                            for eff in frame.effects {
                                pending_effects.push_back(owner_idx, eff);
                            }
                        } else if rc != ERR_RUNTIME {
                            if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                                continue;
                            }
                            let err_msg = format!("actor_deliver_response failed (rc={rc})");
                            let has_existing_entries =
                                !pool.per_actor_replay[owner_idx].entries.is_empty();
                            let Some((err_replay, delivered_msg)) = admit_per_actor_error_replay(
                                &base_req.resource_admission,
                                has_existing_entries,
                                emitted_replay_bytes,
                                effect_id,
                                actor_idx,
                                replay.op,
                                replay.body,
                                "protocol".to_owned(),
                                err_msg,
                            )?
                            else {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "protocol", &delivered_msg);
                            let (erc, eout) = pool.actors[owner_idx].deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode protocol-error WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                validate_actor_chunks_attribution(
                                    &bundle.manifest,
                                    owner_idx,
                                    &frame.chunks,
                                )?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let _ = loop_guard.transition(key, EffectDisposition::Completed);
                                pool.record_replay_entry(
                                    owner_idx,
                                    err_replay,
                                    ReplayAccountingMode::StreamingScripts,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                )?;
                                if let Err(err) = flush_async_swap_only_chunk(
                                    output,
                                    &bundle.manifest,
                                    &base_req.dom_prefix,
                                    &frame.chunks,
                                    &mut report,
                                )
                                .await
                                {
                                    report.queries_cancelled +=
                                        loop_guard.cancel_all(EffectDisposition::Cancelled);
                                    io_aborted = Some(err);
                                    break;
                                }
                                for eff in frame.effects {
                                    pending_effects.push_back(owner_idx, eff);
                                }
                            } else if loop_guard.transition(key, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                        } else if loop_guard.transition(key, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Tagged { variant, raw_json }) => {
                        if !raw_response_budget_enforced
                            && let Some(limit) = max_response_bytes
                            && raw_json.len() > limit
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                                continue;
                            }
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                raw_json.len(),
                                limit
                            );
                            let has_existing_entries =
                                !pool.per_actor_replay[owner_idx].entries.is_empty();
                            let Some((replay, delivered_msg)) = admit_per_actor_error_replay(
                                &base_req.resource_admission,
                                has_existing_entries,
                                emitted_replay_bytes,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "budget".to_owned(),
                                err_msg,
                            )?
                            else {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "budget", &delivered_msg);
                            let (erc, eout) = pool.actors[owner_idx].deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode budget-error WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                                validate_actor_chunks_attribution(
                                    &bundle.manifest,
                                    owner_idx,
                                    &frame.chunks,
                                )?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let _ = loop_guard.transition(key, EffectDisposition::Completed);
                                pool.record_replay_entry(
                                    owner_idx,
                                    replay,
                                    ReplayAccountingMode::StreamingScripts,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                )?;
                                if let Err(err) = flush_async_swap_only_chunk(
                                    output,
                                    &bundle.manifest,
                                    &base_req.dom_prefix,
                                    &frame.chunks,
                                    &mut report,
                                )
                                .await
                                {
                                    report.queries_cancelled +=
                                        loop_guard.cancel_all(EffectDisposition::Cancelled);
                                    io_aborted = Some(err);
                                    break;
                                }
                                for eff in frame.effects {
                                    pending_effects.push_back(owner_idx, eff);
                                }
                            } else if loop_guard.transition(key, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                            continue;
                        }
                        let replay = ReplayEntry {
                            effect_id,
                            actor: actor_idx,
                            op: operation,
                            body: body_json,
                            kind: "tagged",
                            variant: Some(variant),
                            payload: Some(raw_json),
                            code: None,
                            message: None,
                        };
                        let exact_replay_bytes = pool.per_actor_entry_delta_bytes(
                            owner_idx,
                            &replay,
                            ReplayAccountingMode::StreamingScripts,
                        )?;
                        let raw_payload = replay.payload.as_deref().unwrap_or("");
                        if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps)
                            || base_req
                                .resource_admission
                                .response_exceeds_ssr_limit(raw_payload.len())
                            || base_req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, exact_replay_bytes)
                        {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let _ = loop_guard.transition(key, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        let returned = match owned_broker.lock() {
                            Ok(mut b) => b.complete_return(&opened)?,
                            Err(_) => false,
                        };
                        if !returned {
                            if let Ok(mut b) = owned_broker.lock() {
                                let _ = b.cancel(&opened);
                            }
                            let _ = loop_guard.transition(key, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            let mut denied_chunks = Vec::new();
                            if !pool.deliver_denied_for_actor(
                                &bundle.manifest,
                                runtime_profile,
                                &base_req.resource_admission,
                                owner_idx,
                                effect_id,
                                replay.op,
                                replay.body,
                                "broker denied tagged query return",
                                &mut replay_steps,
                                &mut emitted_replay_bytes,
                                &mut report,
                                &mut denied_chunks,
                                &mut pending_effects,
                            )? {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                            }
                            if let Err(err) = flush_async_swap_only_chunk(
                                output,
                                &bundle.manifest,
                                &base_req.dom_prefix,
                                &denied_chunks,
                                &mut report,
                            )
                            .await
                            {
                                report.queries_cancelled +=
                                    loop_guard.cancel_all(EffectDisposition::Cancelled);
                                io_aborted = Some(err);
                                break;
                            }
                            continue;
                        }
                        let encoded = encode_deliver_tagged_response(
                            effect_id,
                            replay.variant.as_deref().unwrap_or(""),
                            raw_payload,
                        );
                        let (rc, out) = pool.actors[owner_idx].deliver_tagged_response(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode tagged-delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            validate_actor_chunks_attribution(
                                &bundle.manifest,
                                owner_idx,
                                &frame.chunks,
                            )?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            let _ = loop_guard.transition(key, EffectDisposition::Completed);
                            pool.record_replay_entry(
                                owner_idx,
                                replay,
                                ReplayAccountingMode::StreamingScripts,
                                &mut emitted_replay_bytes,
                                &mut report,
                            )?;
                            if let Err(err) = flush_async_swap_only_chunk(
                                output,
                                &bundle.manifest,
                                &base_req.dom_prefix,
                                &frame.chunks,
                                &mut report,
                            )
                            .await
                            {
                                report.queries_cancelled +=
                                    loop_guard.cancel_all(EffectDisposition::Cancelled);
                                io_aborted = Some(err);
                                break;
                            }
                            for eff in frame.effects {
                                pending_effects.push_back(owner_idx, eff);
                            }
                        } else if rc != ERR_RUNTIME {
                            if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                                continue;
                            }
                            let err_msg = format!("actor_deliver_tagged_response failed (rc={rc})");
                            let has_existing_entries =
                                !pool.per_actor_replay[owner_idx].entries.is_empty();
                            let Some((err_replay, delivered_msg)) = admit_per_actor_error_replay(
                                &base_req.resource_admission,
                                has_existing_entries,
                                emitted_replay_bytes,
                                effect_id,
                                actor_idx,
                                replay.op,
                                replay.body,
                                "protocol".to_owned(),
                                err_msg,
                            )?
                            else {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "protocol", &delivered_msg);
                            let (erc, eout) = pool.actors[owner_idx].deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode protocol-error WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                validate_actor_chunks_attribution(
                                    &bundle.manifest,
                                    owner_idx,
                                    &frame.chunks,
                                )?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let _ = loop_guard.transition(key, EffectDisposition::Completed);
                                pool.record_replay_entry(
                                    owner_idx,
                                    err_replay,
                                    ReplayAccountingMode::StreamingScripts,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                )?;
                                if let Err(err) = flush_async_swap_only_chunk(
                                    output,
                                    &bundle.manifest,
                                    &base_req.dom_prefix,
                                    &frame.chunks,
                                    &mut report,
                                )
                                .await
                                {
                                    report.queries_cancelled +=
                                        loop_guard.cancel_all(EffectDisposition::Cancelled);
                                    io_aborted = Some(err);
                                    break;
                                }
                                for eff in frame.effects {
                                    pending_effects.push_back(owner_idx, eff);
                                }
                            } else if loop_guard.transition(key, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                        } else if loop_guard.transition(key, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                    AsyncQueryOutcome::Outcome(SsrQueryOutcome::Error { code, message }) => {
                        if let Ok(mut b) = owned_broker.lock() {
                            let _ = b.cancel(&opened);
                        }
                        if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                            if is_non_deferrable_error_code(&code) {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                            } else {
                                let _ = loop_guard.transition(key, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                            }
                            continue;
                        }
                        let has_existing_entries =
                            !pool.per_actor_replay[owner_idx].entries.is_empty();
                        let Some((replay, delivered_msg)) = admit_per_actor_error_replay(
                            &base_req.resource_admission,
                            has_existing_entries,
                            emitted_replay_bytes,
                            effect_id,
                            actor_idx,
                            operation,
                            body_json,
                            code.clone(),
                            message,
                        )?
                        else {
                            if is_non_deferrable_error_code(&code) {
                                let mut broker_ops = LockedBrokerRelayOps {
                                    broker: &owned_broker,
                                };
                                pool.retire_faulted_actor(owner_idx, &mut broker_ops);
                                report.queries_cancelled +=
                                    loop_guard.cancel_actor_pending(owner_idx);
                            } else {
                                let _ = loop_guard.transition(key, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                            }
                            continue;
                        };
                        let encoded = encode_deliver_error(effect_id, &code, &delivered_msg);
                        let (rc, out) = pool.actors[owner_idx].deliver_error(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode error-delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            validate_actor_chunks_attribution(
                                &bundle.manifest,
                                owner_idx,
                                &frame.chunks,
                            )?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            report.queries_failed += 1;
                            let _ = loop_guard.transition(key, EffectDisposition::Completed);
                            pool.record_replay_entry(
                                owner_idx,
                                replay,
                                ReplayAccountingMode::StreamingScripts,
                                &mut emitted_replay_bytes,
                                &mut report,
                            )?;
                            if let Err(err) = flush_async_swap_only_chunk(
                                output,
                                &bundle.manifest,
                                &base_req.dom_prefix,
                                &frame.chunks,
                                &mut report,
                            )
                            .await
                            {
                                report.queries_cancelled +=
                                    loop_guard.cancel_all(EffectDisposition::Cancelled);
                                io_aborted = Some(err);
                                break;
                            }
                            for eff in frame.effects {
                                pending_effects.push_back(owner_idx, eff);
                            }
                        } else if loop_guard.transition(key, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                }
                if replay_steps >= MAX_SSR_REPLAY_STEPS_CRATE {
                    report.queries_cancelled += loop_guard.cancel_all(EffectDisposition::Cancelled);
                    break;
                }
            }
        }
    }

    drop(pending_permit.take());

    if let Some(err) = io_aborted {
        loop_guard.dispose_now();
        pool.dispose_all();
        return Err(err);
    }

    let replay_scripts = format_per_actor_replay_scripts_with_observer(
        &base_req.dom_prefix,
        &pool.per_actor_replay,
        |json| output.replay_batch(&base_req.dom_prefix, json),
    )?;
    debug_assert_eq!(
        replay_scripts.len(),
        emitted_replay_bytes,
        "Option B async replay byte accounting must match exact serialized HTML byte-for-byte"
    );
    debug_assert!(
        base_req
            .resource_admission
            .max_ssr_replay_bytes
            .is_none_or(|lim| replay_scripts.len() <= lim),
        "Option B async emitted replay bytes ({}) must not exceed max_ssr_replay_bytes ({:?})",
        replay_scripts.len(),
        base_req.resource_admission.max_ssr_replay_bytes
    );
    let final_tail = format_final_chunk(bundle, &resolved_page);
    let mut final_html = String::with_capacity(replay_scripts.len() + final_tail.len());
    final_html.push_str(&replay_scripts);
    final_html.push_str(&final_tail);
    let final_len = final_html.len();
    output.write_chunk(final_html.into_bytes()).await?;
    output.flush().await?;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(final_len);

    loop_guard.dispose_now();
    pool.dispose_all();
    report.total_render_us = render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Wake};

    struct FlagWaker {
        woken: AtomicBool,
    }
    impl Wake for FlagWaker {
        fn wake(self: Arc<Self>) {
            self.woken.store(true, Ordering::SeqCst);
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.woken.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn concurrency_limiter_hands_off_wakeup_when_woken_waiter_is_dropped() {
        let limiter = SsrConcurrencyLimiter::new(1);
        let held = limiter.try_acquire().expect("initial permit");

        let w1_flag = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let w2_flag = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let w1 = Waker::from(Arc::clone(&w1_flag));
        let w2 = Waker::from(Arc::clone(&w2_flag));
        let mut cx1 = Context::from_waker(&w1);
        let mut cx2 = Context::from_waker(&w2);

        let mut fut1 = Box::pin(limiter.acquire_async(SsrCancellationToken::new()));
        let mut fut2 = Box::pin(limiter.acquire_async(SsrCancellationToken::new()));

        assert!(fut1.as_mut().poll(&mut cx1).is_pending());
        assert!(fut2.as_mut().poll(&mut cx2).is_pending());

        // Release pops and wakes waiter 1; waiter 2 is still queued.
        drop(held);
        assert!(w1_flag.woken.load(Ordering::SeqCst));
        assert!(!w2_flag.woken.load(Ordering::SeqCst));

        // Dropping woken waiter 1 BEFORE polling it again MUST forward the wakeup
        // to waiter 2 so waiter 2 never stalls!
        drop(fut1);
        assert!(
            w2_flag.woken.load(Ordering::SeqCst),
            "dropping woken AcquirePermitFuture must wake next waiter"
        );
        match fut2.as_mut().poll(&mut cx2) {
            Poll::Ready(Some(_permit)) => {}
            other => panic!(
                "expected waiter 2 to acquire permit, got {:?}",
                other.is_ready()
            ),
        }
    }

    #[test]
    fn timer_wheel_deduplicates_repeated_same_deadline_polls() {
        let slot = allocate_timer_slot();
        let deadline = Instant::now() + Duration::from_secs(30);
        let waker = Waker::from(Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        }));

        let wheel = global_timer_wheel();
        for _ in 0..50 {
            schedule_deadline_wake_slot(slot, deadline, &waker);
        }
        let slot_entries = wheel
            .state
            .lock()
            .unwrap()
            .heap
            .iter()
            .filter(|Reverse(entry)| entry.slot_id == slot)
            .count();
        assert_eq!(
            slot_entries, 1,
            "repeated same-deadline polls must not push duplicate TimerEntry items for slot"
        );
        assert!(wheel.state.lock().unwrap().active_slots.contains_key(&slot));

        cancel_timer_slot(slot);
        assert!(!wheel.state.lock().unwrap().active_slots.contains_key(&slot));
    }

    #[test]
    fn cancellation_token_unregisters_wakers_when_futures_drop() {
        let token = SsrCancellationToken::new();
        let waker = Waker::from(Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        }));
        let mut cx = Context::from_waker(&waker);

        {
            let mut fut = Box::pin(token.cancelled());
            assert!(fut.as_mut().poll(&mut cx).is_pending());
            assert_eq!(token.registered_waker_count(), 1);
        }
        assert_eq!(
            token.registered_waker_count(),
            0,
            "dropping CancelledFuture must unregister its waker from shared token"
        );

        let limiter = SsrConcurrencyLimiter::new(1);
        let _held = limiter.try_acquire().expect("hold permit");
        {
            let mut pf = Box::pin(limiter.acquire_async(token.clone()));
            assert!(pf.as_mut().poll(&mut cx).is_pending());
            assert_eq!(token.registered_waker_count(), 1);
        }
        assert_eq!(
            token.registered_waker_count(),
            0,
            "dropping AcquirePermitFuture must unregister its waker from shared token"
        );
    }

    #[test]
    fn concurrency_limiter_preserves_fifo_order_on_repoll() {
        let limiter = SsrConcurrencyLimiter::new(1);
        let held = limiter.try_acquire().expect("initial permit");

        let f1a = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let f1b = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let f2 = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let f3 = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let w1a = Waker::from(Arc::clone(&f1a));
        let w1b = Waker::from(Arc::clone(&f1b));
        let w2 = Waker::from(Arc::clone(&f2));
        let w3 = Waker::from(Arc::clone(&f3));

        let mut fut1 = Box::pin(limiter.acquire_async(SsrCancellationToken::new()));
        let mut fut2 = Box::pin(limiter.acquire_async(SsrCancellationToken::new()));
        let mut fut3 = Box::pin(limiter.acquire_async(SsrCancellationToken::new()));

        assert!(
            fut1.as_mut()
                .poll(&mut Context::from_waker(&w1a))
                .is_pending()
        );
        assert!(
            fut2.as_mut()
                .poll(&mut Context::from_waker(&w2))
                .is_pending()
        );
        assert!(
            fut3.as_mut()
                .poll(&mut Context::from_waker(&w3))
                .is_pending()
        );

        // Spurious re-poll of waiter 1 with a new waker must update in place
        // and MUST NOT move waiter 1 behind waiters 2 and 3.
        assert!(
            fut1.as_mut()
                .poll(&mut Context::from_waker(&w1b))
                .is_pending()
        );

        drop(held);
        assert!(
            f1b.woken.load(Ordering::SeqCst),
            "waiter 1's updated waker must be woken first (FIFO preserved)"
        );
        assert!(
            !f2.woken.load(Ordering::SeqCst) && !f3.woken.load(Ordering::SeqCst),
            "later waiters must not jump ahead of waiter 1"
        );
        let p1 = match fut1.as_mut().poll(&mut Context::from_waker(&w1b)) {
            Poll::Ready(Some(p)) => p,
            _ => panic!("waiter 1 must acquire permit first"),
        };
        drop(p1);
        assert!(f2.woken.load(Ordering::SeqCst));
        assert!(!f3.woken.load(Ordering::SeqCst));
    }

    #[test]
    fn timer_wheel_prunes_stale_entries_and_survives_panicking_waker() {
        struct PanicWaker;
        impl Wake for PanicWaker {
            fn wake(self: Arc<Self>) {
                panic!("simulated panicking waker");
            }
            fn wake_by_ref(self: &Arc<Self>) {
                panic!("simulated panicking waker");
            }
        }

        // 1. Lazy pruning bounds stale heap entries after cancelling many timers.
        let far = Instant::now() + Duration::from_secs(60);
        let benign = Waker::from(Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        }));
        for _ in 0..120 {
            let slot = allocate_timer_slot();
            schedule_deadline_wake_slot(slot, far, &benign);
            cancel_timer_slot(slot);
        }
        {
            let wheel = global_timer_wheel();
            let guard = wheel.state.lock().unwrap();
            let cap = guard
                .active_slots
                .len()
                .saturating_mul(2)
                .saturating_add(64);
            assert!(
                guard.heap.len() <= cap,
                "stale timer heap entries must be lazily pruned (heap={}, cap={cap})",
                guard.heap.len()
            );
        }

        // 2. A panicking waker must NOT kill the global timer thread.
        let panic_slot = allocate_timer_slot();
        let panic_waker = Waker::from(Arc::new(PanicWaker));
        schedule_deadline_wake_slot(
            panic_slot,
            Instant::now() + Duration::from_millis(10),
            &panic_waker,
        );

        let ok_flag = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let ok_waker = Waker::from(Arc::clone(&ok_flag));
        let ok_slot = allocate_timer_slot();
        schedule_deadline_wake_slot(
            ok_slot,
            Instant::now() + Duration::from_millis(35),
            &ok_waker,
        );

        let start = Instant::now();
        while !ok_flag.woken.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            ok_flag.woken.load(Ordering::SeqCst),
            "timer wheel thread must keep waking later timers after a panicking waker"
        );
        cancel_timer_slot(panic_slot);
        cancel_timer_slot(ok_slot);
    }

    #[test]
    fn backpressured_render_releases_global_permit_to_peer_immediately() {
        const TWO_QUERY_SRC: &str = r#"
app "Backpressure Permit Handoff" {
  layout main;

  record Req { tag: text; }
  record Res { val: text; }

  capability q_one query(Req)->Res;
  capability q_two query(Req)->Res;

  actor dash {
    uses q_one, q_two;
    resource first: Res = q_one(Req { tag: "a" });
    resource second: Res = q_two(Req { tag: "b" });
    view {
      <section>
        <p>{#if has_value(first.data)}{value_or(first.data, Res { val: "" }).val}{:else}loading-1{/if}</p>
        <p>{#if has_value(second.data)}{value_or(second.data, Res { val: "" }).val}{:else}loading-2{/if}</p>
      </section>
    }
  }
}
"#;
        const TWO_QUERY_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Req": { "tag": "text" },
    "Res": { "val": "text" }
  },
  "providers": {
    "p_one": { "transport": "json", "path": "/api/one" },
    "p_two": { "transport": "json", "path": "/api/two" }
  },
  "operations": {
    "q_one": { "kind": "query", "input": { "record": "Req" }, "output": { "record": "Res" }, "binding": "p_one" },
    "q_two": { "kind": "query", "input": { "record": "Req" }, "output": { "record": "Res" }, "binding": "p_two" }
  },
  "actors": {
    "dash": { "reads": [], "uses": ["q_one", "q_two"] }
  }
}"#;
        let policy: wodget::check::Policy = serde_json::from_str(TWO_QUERY_POLICY).unwrap();
        let rt_dir =
            std::env::temp_dir().join(format!("wodget-ssr-async-unit-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&rt_dir);
        std::fs::create_dir_all(&rt_dir).expect("mkdir stub runtime dir");
        let stub_wasm = b"\0asm\x01\0\0\0";
        std::fs::write(rt_dir.join("actor_wasm_runtime.wasm"), stub_wasm).unwrap();
        std::fs::write(rt_dir.join("actor_wasm_runtime_core.wasm"), stub_wasm).unwrap();
        std::fs::write(rt_dir.join("fetch_broker_wasm.wasm"), stub_wasm).unwrap();
        let wasm_bundle = wodget::wasm::compile_wasm(
            TWO_QUERY_SRC,
            &policy,
            wodget::web::profile::Profile::Uix1,
            &wodget::wasm::WasmEmitOptions {
                enable_ssr: true,
                runtime_dir: Some(rt_dir.clone()),
                ..Default::default()
            },
        )
        .expect("compile 2-query SSR app");
        let _ = std::fs::remove_dir_all(&rt_dir);
        let ssr_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("SsrBundle");
        let prepared = PreparedBundle::from_bundle(ssr_bundle).expect("PreparedBundle");

        struct GateState {
            ready: bool,
            waker: Option<Waker>,
        }
        struct GatedFirstQueryTransport {
            gate: Arc<Mutex<GateState>>,
            q1_calls: AtomicUsize,
            q2_calls: AtomicUsize,
        }
        impl AsyncSsrTransport for GatedFirstQueryTransport {
            fn execute_query_async<'a>(
                &'a self,
                req: SsrQueryRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
                if req.path == "/api/one" {
                    let call_idx = self.q1_calls.fetch_add(1, Ordering::SeqCst);
                    if call_idx == 0 {
                        let gate = Arc::clone(&self.gate);
                        return Box::pin(poll_fn(move |cx| {
                            let mut st = gate.lock().unwrap();
                            if st.ready {
                                Poll::Ready(SsrQueryOutcome::OkJson(
                                    r#"{"val":"first-a"}"#.to_owned(),
                                ))
                            } else {
                                st.waker = Some(cx.waker().clone());
                                Poll::Pending
                            }
                        }));
                    }
                    Box::pin(async { SsrQueryOutcome::OkJson(r#"{"val":"first-b"}"#.to_owned()) })
                } else {
                    self.q2_calls.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async { SsrQueryOutcome::OkJson(r#"{"val":"second"}"#.to_owned()) })
                }
            }

            fn execute_http_async<'a>(
                &'a self,
                _req: SsrHttpRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
                Box::pin(async { SsrHttpOutcome::Defer })
            }
        }

        let gate = Arc::new(Mutex::new(GateState {
            ready: false,
            waker: None,
        }));
        let transport = Arc::new(GatedFirstQueryTransport {
            gate: Arc::clone(&gate),
            q1_calls: AtomicUsize::new(0),
            q2_calls: AtomicUsize::new(0),
        });
        let global_limiter = SsrConcurrencyLimiter::new(1);

        let (mut tx_a, rx_a) = bounded_chunk_channel(1);
        let req_a = AsyncSsrRequest::new("/", "")
            .with_deadline_ms(5_000)
            .with_max_concurrency(2)
            .with_global_limiter(Arc::clone(&global_limiter));
        let mut fut_a = Box::pin(stream_page_prepared_async(
            &prepared,
            &req_a,
            Arc::clone(&transport),
            &mut tx_a,
        ));

        let waker_a_flag = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let waker_a = Waker::from(Arc::clone(&waker_a_flag));
        let mut cx_a = Context::from_waker(&waker_a);

        // 1. Poll Render A: flushes Chunk 1 into capacity-1 `tx_a` (now FULL),
        //    acquires the sole global permit for `q_one`, queues `q_two`, and
        //    registers Render A's `permit_fut` on `global_limiter`.
        assert!(fut_a.as_mut().poll(&mut cx_a).is_pending());
        assert_eq!(
            rx_a.buffered_len(),
            1,
            "Chunk 1 must fill BoundedChunkSender(1)"
        );
        assert_eq!(
            global_limiter.in_use(),
            1,
            "Render A holds the sole global permit"
        );
        assert_eq!(transport.q1_calls.load(Ordering::SeqCst), 1);

        // 2. Start Peer Render B sharing `global_limiter(1)` with an unblocked sink.
        let mut out_b = VecAsyncOutput::new();
        let req_b = AsyncSsrRequest::new("/", "")
            .with_deadline_ms(5_000)
            .with_max_concurrency(2)
            .with_global_limiter(Arc::clone(&global_limiter));
        let mut fut_b = Box::pin(stream_page_prepared_async(
            &prepared,
            &req_b,
            Arc::clone(&transport),
            &mut out_b,
        ));
        let waker_b_flag = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let waker_b = Waker::from(Arc::clone(&waker_b_flag));
        let mut cx_b = Context::from_waker(&waker_b);

        // Poll Peer Render B: flushes Chunk 1, then parks waiting on `global_limiter`.
        assert!(fut_b.as_mut().poll(&mut cx_b).is_pending());
        assert!(!waker_b_flag.woken.load(Ordering::SeqCst));
        assert_eq!(
            transport.q1_calls.load(Ordering::SeqCst),
            1,
            "Peer Render B must not dispatch while Render A holds the permit"
        );

        // 3. Complete Render A's active query `q_one` while `rx_a` is STILL full!
        {
            let mut st = gate.lock().unwrap();
            st.ready = true;
            if let Some(w) = st.waker.take() {
                w.wake();
            }
        }
        // Poll Render A: processes `QueryCompleted`, drops `permit_fut` BEFORE
        // dropping `_permit`, wakes Peer Render B, then suspends on backpressured `tx_a`!
        assert!(
            fut_a.as_mut().poll(&mut cx_a).is_pending(),
            "Render A must suspend on full BoundedChunkSender(1)"
        );
        assert_eq!(
            rx_a.buffered_len(),
            1,
            "Render A is still blocked on backpressure"
        );
        assert_eq!(
            global_limiter.in_use(),
            0,
            "Render A must have released the global permit before suspending on backpressure"
        );
        assert!(
            waker_b_flag.woken.load(Ordering::SeqCst),
            "releasing Render A's permit must IMMEDIATELY wake Peer Render B (not Render A's dropped permit_fut)"
        );

        // 4. While Render A is STILL suspended on backpressure, Peer Render B
        //    acquires the permit immediately and runs to full completion!
        let mut peer_b_report = None;
        for _ in 0..32 {
            if let Poll::Ready(res) = fut_b.as_mut().poll(&mut cx_b) {
                peer_b_report = Some(res.expect("Peer Render B succeeds"));
                break;
            }
        }
        let rep_b = peer_b_report.expect(
            "Peer Render B must complete immediately while Render A is still backpressured",
        );
        assert_eq!(rep_b.queries_completed, 2);
        assert_eq!(
            rx_a.buffered_len(),
            1,
            "Render A remained blocked throughout Peer B"
        );

        // 5. Now drain `rx_a` and drive Render A to completion cleanly.
        let mut chunks_a = Vec::new();
        let mut render_a_report = None;
        for _ in 0..64 {
            while let Some(chunk) = rx_a.try_recv() {
                chunks_a.push(chunk);
            }
            if let Poll::Ready(res) = fut_a.as_mut().poll(&mut cx_a) {
                render_a_report = Some(res.expect("Render A succeeds once drained"));
                break;
            }
        }
        while let Some(chunk) = rx_a.try_recv() {
            chunks_a.push(chunk);
        }
        let rep_a = render_a_report.expect("Render A completes after consumer drains");
        assert_eq!(rep_a.queries_completed, 2);
        assert_eq!(global_limiter.in_use(), 0);
        assert!(chunks_a.len() >= 3);
    }

    #[test]
    fn bounded_chunk_channel_survives_panicking_wakers() {
        struct PanicWaker;
        impl Wake for PanicWaker {
            fn wake(self: Arc<Self>) {
                panic!("simulated channel waker panic");
            }
            fn wake_by_ref(self: &Arc<Self>) {
                panic!("simulated channel waker panic");
            }
        }

        let (mut tx, mut rx) = bounded_chunk_channel(1);
        let panic_waker = Waker::from(Arc::new(PanicWaker));
        let ok_flag = Arc::new(FlagWaker {
            woken: AtomicBool::new(false),
        });
        let ok_waker = Waker::from(Arc::clone(&ok_flag));

        // Register a panicking rx waker and a benign rx waker, then write a chunk.
        {
            let mut r1 = Box::pin(rx.recv());
            assert!(
                r1.as_mut()
                    .poll(&mut Context::from_waker(&panic_waker))
                    .is_pending()
            );
            assert!(
                r1.as_mut()
                    .poll(&mut Context::from_waker(&ok_waker))
                    .is_pending()
            );
        }
        {
            let mut w1 = tx.write_chunk(b"chunk-1".to_vec());
            assert!(matches!(
                w1.as_mut().poll(&mut Context::from_waker(&ok_waker)),
                Poll::Ready(Ok(()))
            ));
        }
        assert!(
            ok_flag.woken.load(Ordering::SeqCst),
            "benign rx waker must still be woken after an earlier rx waker panics"
        );

        // Fill channel and register panicking + benign tx wakers, then drain via try_recv.
        ok_flag.woken.store(false, Ordering::SeqCst);
        {
            let mut w2 = tx.write_chunk(b"chunk-2".to_vec());
            assert!(
                w2.as_mut()
                    .poll(&mut Context::from_waker(&panic_waker))
                    .is_pending()
            );
            assert!(
                w2.as_mut()
                    .poll(&mut Context::from_waker(&ok_waker))
                    .is_pending()
            );
            assert_eq!(rx.try_recv().as_deref(), Some(b"chunk-1".as_slice()));
            assert!(
                ok_flag.woken.load(Ordering::SeqCst),
                "benign tx waker must still be woken after an earlier tx waker panics"
            );
        }

        // Dropping tx/rx with panicking wakers must not abort/unwind.
        {
            let mut r2 = Box::pin(rx.recv());
            assert!(
                r2.as_mut()
                    .poll(&mut Context::from_waker(&panic_waker))
                    .is_pending()
            );
        }
        drop(tx);
        drop(rx);
    }
}
