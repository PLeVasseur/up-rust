// SPDX-License-Identifier: Apache-2.0
#![forbid(unsafe_code)]

//! Clean-room bounded in-memory uProtocol loopback transport (`std` only, zero external crates
//! beyond workspace `up-core` and `up-rust`).
//!
//! > `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! > `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`
//!
//! All transport state lives in a single `Arc<Core>` holding one `Mutex<State>`, two `Condvar`s
//! (`listener_cv`, `rpc_cv`), and a lazily started transport-owned async driver for parked
//! [`up_rust::UListener`] callbacks. [`InMemoryTransport`] implements [`up_rust::UTransport`] and
//! [`up_rust::TransportIdentity`] alongside its bounded synchronous loopback methods
//! (`register_listener`, `publish`, `send_notification`, `send_request`, `send_response`, `call`).
//! Listener registration validates filters and checks duplicates and capacity bounds before any
//! allocation, RAII [`ListenerGuard`] drop and [`ListenerGuard::revoke`] wake parked
//! [`ListenerReceiver`] threads promptly, [`up_rust::ListenerGuard::unregister`] closes admission
//! immediately and waits for in-flight callbacks of that registration generation while exempting
//! self-unregistration from inside the callback itself, single-response RPC correlation assigns
//! monotonic waiter IDs, resolves endpoints against [`LocalAuthority`], checks inclusive TTL
//! freshness (`now <= deadline`) against both monotonic time and UUIDv7 creation wall time before
//! admission, dequeue, and each fan-out callback, refuses unreliable or regressing clock samples
//! fail-closed with [`TransportError::ClockUnavailable`], and refuses poisoned mutexes fail-closed
//! without recovery.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::future::Future;
use std::ops::Deref;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::Duration;

pub use up_core::{EncodingId, UCode, UMessageType, UUID, UUri};
use up_rust::platform::SystemWallClock;
pub use up_rust::platform::{MonotonicClock, StdMonotonicClock, WallClock};
use up_rust::transport::spi::{self, ListenerHandle};
use up_rust::{
    BoxFuture, CommitError, Exposure, ListenerId, SendFuture, TransportId, TransportIdentity,
    UListener, UTransport,
};
pub use up_rust::{
    LocalAuthority, MessageFilter, MessageFilterError, UAttributes, UMessage, UStatus,
};

/// Upper bound on any single `Condvar::wait_timeout` slice so OS `timespec` arithmetic never
/// overflows on 32-bit or 64-bit targets even when a caller supplies `Duration::MAX`.
const MAX_CV_WAIT_SLICE: Duration = Duration::from_secs(3_600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveCallback {
    transport_id: TransportId,
    listener_id: ListenerId,
    invocation_id: u64,
}

const INLINE_CALLBACK_STACK: usize = 16;

struct CallbackStack {
    inline: [Option<ActiveCallback>; INLINE_CALLBACK_STACK],
    inline_len: usize,
    overflow: Vec<ActiveCallback>,
}

impl CallbackStack {
    const fn new() -> Self {
        Self {
            inline: [None; INLINE_CALLBACK_STACK],
            inline_len: 0,
            overflow: Vec::new(),
        }
    }

    fn push(&mut self, entry: ActiveCallback) {
        if let Some(slot) = self.inline.get_mut(self.inline_len) {
            *slot = Some(entry);
            self.inline_len = self.inline_len.saturating_add(1);
        } else {
            self.overflow.push(entry);
        }
    }

    fn pop(&mut self) {
        if !self.overflow.is_empty() {
            let _ = self.overflow.pop();
            if self.overflow.is_empty() {
                // Release heap capacity once overflow drains so TLS retains 0 B at idle.
                self.overflow = Vec::new();
            }
        } else if self.inline_len > 0 {
            self.inline_len = self.inline_len.saturating_sub(1);
            if let Some(slot) = self.inline.get_mut(self.inline_len) {
                *slot = None;
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.inline_len == 0 && self.overflow.is_empty()
    }

    fn top(&self) -> Option<ActiveCallback> {
        if let Some(entry) = self.overflow.last() {
            Some(*entry)
        } else if self.inline_len > 0 {
            self.inline
                .get(self.inline_len.saturating_sub(1))
                .copied()
                .flatten()
        } else {
            None
        }
    }
}

#[expect(
    clippy::disallowed_types,
    reason = "audited RAII reentrancy stack tracking only active callbacks on the current thread; empty at every top-level boundary"
)]
mod reentrancy {
    use super::{CallbackStack, RefCell};

    std::thread_local! {
        pub(super) static ACTIVE_CALLBACKS: RefCell<CallbackStack> =
            const { RefCell::new(CallbackStack::new()) };
    }
}

use reentrancy::ACTIVE_CALLBACKS;

struct ActiveCallbackScope;

impl ActiveCallbackScope {
    fn enter(transport_id: TransportId, listener_id: ListenerId, invocation_id: u64) -> Self {
        ACTIVE_CALLBACKS.with(|stack| {
            stack.borrow_mut().push(ActiveCallback {
                transport_id,
                listener_id,
                invocation_id,
            });
        });
        Self
    }
}

impl Drop for ActiveCallbackScope {
    fn drop(&mut self) {
        ACTIVE_CALLBACKS.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

fn is_in_any_callback() -> bool {
    ACTIVE_CALLBACKS.with(|stack| !stack.borrow().is_empty())
}

fn is_top_callback(transport_id: TransportId, listener_id: ListenerId, invocation_id: u64) -> bool {
    ACTIVE_CALLBACKS.with(|stack| {
        stack.borrow().top()
            == Some(ActiveCallback {
                transport_id,
                listener_id,
                invocation_id,
            })
    })
}

enum TransportClock {
    System(StdMonotonicClock),
    Custom(Arc<dyn MonotonicClock>),
}

impl TransportClock {
    fn tick_ms(&self) -> Option<u64> {
        match self {
            Self::System(clock) => clock.tick_ms(),
            Self::Custom(clock) => clock.tick_ms(),
        }
    }
}

impl fmt::Debug for TransportClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::System(clock) => f.debug_tuple("System").field(clock).finish(),
            Self::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

enum TransportWallClock {
    None,
    System(SystemWallClock),
    Custom(Arc<dyn WallClock>),
}

impl TransportWallClock {
    fn sample(&self, need_wall: bool) -> Result<Option<u64>, TransportError> {
        match self {
            Self::None => Ok(None),
            Self::System(clock) => {
                if need_wall {
                    clock
                        .now_ms()
                        .map(Some)
                        .ok_or(TransportError::ClockUnavailable)
                } else {
                    Ok(None)
                }
            }
            Self::Custom(clock) => clock
                .now_ms()
                .map(Some)
                .ok_or(TransportError::ClockUnavailable),
        }
    }
}

impl fmt::Debug for TransportWallClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::System(clock) => f.debug_tuple("System").field(clock).finish(),
            Self::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ClockSample {
    mono_ms: u64,
    wall_ms: Option<u64>,
}

/// Inclusive TTL cutoff across monotonic and (when configured) UUIDv7 creation-time wall clocks.
///
/// Expiry uses strict `now > deadline` (`now == deadline` stays live per `Message.fresh` and
/// `isWithinDeadline`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MessageDeadline {
    mono_ms: u64,
    wall_ms: Option<u64>,
}

impl MessageDeadline {
    fn is_expired(self, now: ClockSample) -> bool {
        now.mono_ms > self.mono_ms
            || match (now.wall_ms, self.wall_ms) {
                (Some(w_now), Some(w_dl)) => w_now > w_dl,
                _ => false,
            }
    }

    fn earlier(self, other: Self) -> Self {
        Self {
            mono_ms: self.mono_ms.min(other.mono_ms),
            wall_ms: match (self.wall_ms, other.wall_ms) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            },
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "in-memory transport bounded condvar wait until TTL or caller timeout"
)]
fn wait_timeout<'a>(
    cv: &Condvar,
    guard: MutexGuard<'a, State>,
    timeout: Duration,
) -> Result<MutexGuard<'a, State>, TransportError> {
    cv.wait_timeout(guard, timeout.min(MAX_CV_WAIT_SLICE))
        .map(|(state, _)| state)
        .map_err(|_| TransportError::Poisoned)
}

/// Converts a wait [`Duration`] into whole milliseconds, rounding any non-zero sub-millisecond
/// remainder up so sub-millisecond waits never collapse to zero and saturating at `u64::MAX`.
fn duration_to_ms_ceil(timeout: Duration) -> u64 {
    if timeout.is_zero() {
        return 0;
    }
    let whole_ms = timeout.as_millis();
    let has_subms = timeout
        .subsec_nanos()
        .checked_rem(1_000_000)
        .is_some_and(|rem| rem != 0);
    let ceil_ms = if has_subms {
        whole_ms.saturating_add(1)
    } else {
        whole_ms
    };
    u64::try_from(ceil_ms).unwrap_or(u64::MAX)
}

/// Computes a finite monotonic millisecond deadline for `now_ms + timeout`, saturating cleanly
/// at `u64::MAX` rather than overflowing.
fn saturating_deadline_ms(now_ms: u64, timeout: Duration) -> u64 {
    now_ms.saturating_add(duration_to_ms_ceil(timeout))
}

/// Compares two concrete URIs after resolving any unnamed (`""`) authority against `local`.
/// Wildcard authorities (`"*"`) are never substituted.
fn uri_resolved_eq(lhs: &UUri, rhs: &UUri, local: &LocalAuthority) -> bool {
    fn resolved_authority<'a>(
        uri: &'a UUri,
        local: &'a LocalAuthority,
    ) -> &'a up_core::AuthorityName {
        if uri.has_unnamed_authority() {
            local.as_authority()
        } else {
            uri.authority()
        }
    }
    resolved_authority(lhs, local) == resolved_authority(rhs, local)
        && lhs.entity_id() == rhs.entity_id()
        && lhs.uentity_major_version() == rhs.uentity_major_version()
        && lhs.resource_id() == rhs.resource_id()
}

/// Resource bounds for [`InMemoryTransport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct TransportConfig {
    /// Maximum simultaneously registered listeners.
    pub max_listeners: usize,
    /// Maximum queued messages per listener receiver (and unmatched pull queue).
    pub max_queue_len: usize,
    /// Maximum simultaneously pending RPC waiters.
    pub max_pending_rpcs: usize,
    /// Maximum payload length in bytes admitted by the transport.
    pub max_payload_bytes: usize,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            max_listeners: 16,
            max_queue_len: 8,
            max_pending_rpcs: 16,
            max_payload_bytes: 1024,
        }
    }
}

/// Errors returned by [`InMemoryTransport`] and its handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum TransportError {
    /// An active listener with an equivalent resolved filter is already registered.
    DuplicateListener,
    /// Registering another listener would exceed [`TransportConfig::max_listeners`].
    ListenerCapacityExceeded,
    /// The paired [`ListenerGuard`] was revoked or dropped.
    ListenerClosed,
    /// At least one matching listener queue reached [`TransportConfig::max_queue_len`].
    QueueFull,
    /// No active listener matched the RPC request.
    NoMatchingListener,
    /// Starting another RPC would exceed [`TransportConfig::max_pending_rpcs`].
    RpcCapacityExceeded,
    /// An in-flight RPC waiter already uses the same request [`UUID`].
    DuplicateRequestId,
    /// No live pending RPC request matched the response correlation ID.
    NoMatchingRequest,
    /// A response was already correlated to the pending RPC request.
    DuplicateResponse,
    /// The response source or sink did not match the pending RPC request endpoints.
    CorrelationMismatch,
    /// The message payload exceeded [`TransportConfig::max_payload_bytes`].
    PayloadTooLarge {
        /// Actual payload length in bytes.
        len: usize,
        /// Configured upper bound in bytes.
        max: usize,
    },
    /// The listener filter addresses violated uProtocol filter rules.
    InvalidFilter(MessageFilterError),
    /// The message violated transport preconditions for the requested verb.
    InvalidMessage(&'static str),
    /// The message or RPC TTL elapsed before delivery or dequeue.
    Expired,
    /// A bounded wait timed out before a message arrived or the TTL expired.
    Timeout,
    /// The single-response [`RpcWaiter`] already completed or expired.
    AlreadyCompleted,
    /// The monotonic or wall clock returned no sample or moved backwards.
    ClockUnavailable,
    /// The internal transport mutex was poisoned; all operations refuse fail-closed.
    Poisoned,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateListener => f.write_str("duplicate listener filter"),
            Self::ListenerCapacityExceeded => f.write_str("listener capacity exceeded"),
            Self::ListenerClosed => f.write_str("listener closed or revoked"),
            Self::QueueFull => f.write_str("listener queue full"),
            Self::NoMatchingListener => f.write_str("no matching active listener"),
            Self::RpcCapacityExceeded => f.write_str("pending RPC capacity exceeded"),
            Self::DuplicateRequestId => f.write_str("duplicate in-flight request id"),
            Self::NoMatchingRequest => f.write_str("no matching pending RPC request"),
            Self::DuplicateResponse => f.write_str("response already correlated for request"),
            Self::CorrelationMismatch => f.write_str("response endpoints do not match request"),
            Self::PayloadTooLarge { len, max } => {
                write!(f, "payload length {len} exceeds bound {max}")
            }
            Self::InvalidFilter(err) => write!(f, "invalid listener filter: {err}"),
            Self::InvalidMessage(reason) => write!(f, "invalid message: {reason}"),
            Self::Expired => f.write_str("message or RPC TTL expired"),
            Self::Timeout => f.write_str("wait timed out before deadline"),
            Self::AlreadyCompleted => f.write_str("RPC waiter already completed"),
            Self::ClockUnavailable => f.write_str("clock sample unavailable or regressed"),
            Self::Poisoned => f.write_str("internal lock poisoned"),
        }
    }
}

impl Error for TransportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidFilter(err) => Some(err),
            _ => None,
        }
    }
}

impl From<TransportError> for UStatus {
    fn from(error: TransportError) -> Self {
        let code = match error {
            TransportError::DuplicateListener
            | TransportError::DuplicateRequestId
            | TransportError::DuplicateResponse => UCode::AlreadyExists,
            TransportError::ListenerCapacityExceeded
            | TransportError::QueueFull
            | TransportError::RpcCapacityExceeded => UCode::ResourceExhausted,
            TransportError::ListenerClosed
            | TransportError::NoMatchingListener
            | TransportError::NoMatchingRequest => UCode::NotFound,
            TransportError::CorrelationMismatch
            | TransportError::PayloadTooLarge { .. }
            | TransportError::InvalidFilter(_)
            | TransportError::InvalidMessage(_) => UCode::InvalidArgument,
            TransportError::Expired | TransportError::Timeout => UCode::DeadlineExceeded,
            TransportError::AlreadyCompleted => UCode::FailedPrecondition,
            TransportError::ClockUnavailable => UCode::Unavailable,
            TransportError::Poisoned => UCode::Internal,
        };
        UStatus::fail(code, error.to_string())
    }
}

#[derive(Debug, Default)]
struct DeliveryTrackerState {
    remaining: usize,
    error: Option<TransportError>,
    waker: Option<Waker>,
}

/// Tracks completion of one `UTransport::send` batch independently of [`SendFuture`]'s lifetime.
///
/// Dropping `SendFuture` only drops its handle to this tracker; accepted work stays owned by the
/// transport queues and async driver.
#[derive(Debug)]
struct DeliveryTracker {
    state: Mutex<DeliveryTrackerState>,
}

impl DeliveryTracker {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(DeliveryTrackerState::default()),
        })
    }

    fn issue_handle(self: &Arc<Self>) -> DeliveryHandle {
        if let Ok(mut state) = self.state.lock() {
            state.remaining = state.remaining.saturating_add(1);
        }
        DeliveryHandle {
            tracker: Arc::clone(self),
        }
    }

    fn poll_complete(&self, cx: &mut Context<'_>) -> Poll<Option<TransportError>> {
        let Ok(mut state) = self.state.lock() else {
            return Poll::Ready(Some(TransportError::Poisoned));
        };
        if state.remaining == 0 {
            return Poll::Ready(state.error);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[derive(Debug)]
struct DeliveryHandle {
    tracker: Arc<DeliveryTracker>,
}

impl DeliveryHandle {
    fn record_error(&self, err: TransportError) {
        if let Ok(mut state) = self.tracker.state.lock()
            && state.error.is_none()
        {
            state.error = Some(err);
        }
    }
}

impl Drop for DeliveryHandle {
    fn drop(&mut self) {
        let waker = if let Ok(mut state) = self.tracker.state.lock() {
            state.remaining = state.remaining.saturating_sub(1);
            if state.remaining == 0 {
                state.waker.take()
            } else {
                None
            }
        } else {
            None
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

#[derive(Debug)]
struct QueuedMessage {
    message: UMessage,
    deadline: Option<MessageDeadline>,
    delivery: Option<DeliveryHandle>,
}

impl QueuedMessage {
    fn is_expired(&self, now: ClockSample) -> bool {
        self.deadline.is_some_and(|dl| dl.is_expired(now))
    }

    fn has_wall_deadline(&self) -> bool {
        self.deadline.is_some_and(|dl| dl.wall_ms.is_some())
    }
}

struct PushRegistration {
    listener: Arc<dyn UListener>,
}

enum ListenerSink {
    Queue {
        queue: VecDeque<QueuedMessage>,
        receiver_alive: bool,
    },
    Push {
        registration: Arc<PushRegistration>,
        refs: usize,
        draining: bool,
        owed: VecDeque<QueuedMessage>,
        running_invocation: Option<u64>,
        unregister_wakers: Vec<(u64, Waker)>,
    },
}

impl fmt::Debug for ListenerSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Queue {
                queue,
                receiver_alive,
            } => f
                .debug_struct("Queue")
                .field("queued", &queue.len())
                .field("receiver_alive", receiver_alive)
                .finish(),
            Self::Push {
                refs,
                draining,
                owed,
                running_invocation,
                ..
            } => f
                .debug_struct("Push")
                .field("refs", refs)
                .field("draining", draining)
                .field("owed", &owed.len())
                .field("running", &running_invocation.is_some())
                .finish(),
        }
    }
}

#[derive(Debug)]
struct ListenerSlot {
    id: ListenerId,
    filter: MessageFilter,
    sink: ListenerSink,
}

#[derive(Debug)]
struct RpcWaiterSlot {
    waiter_id: u64,
    request_id: UUID,
    expected_responder: UUri,
    expected_caller: UUri,
    deadline: MessageDeadline,
    response: Option<QueuedMessage>,
}

#[derive(Debug, Default)]
struct State {
    next_waiter_id: u64,
    next_invocation_id: u64,
    next_unregister_waiter_id: u64,
    last_tick_ms: Option<u64>,
    parked_receivers: usize,
    parked_waiters: usize,
    listeners: Vec<ListenerSlot>,
    waiters: Vec<RpcWaiterSlot>,
    pull_queue: VecDeque<QueuedMessage>,
}

impl State {
    fn has_wall_deadlines(&self) -> bool {
        self.waiters.iter().any(|w| w.deadline.wall_ms.is_some())
            || self.pull_queue.iter().any(QueuedMessage::has_wall_deadline)
            || self.listeners.iter().any(|slot| match &slot.sink {
                ListenerSink::Queue { queue, .. } => {
                    queue.iter().any(QueuedMessage::has_wall_deadline)
                }
                ListenerSink::Push { owed, .. } => {
                    owed.iter().any(QueuedMessage::has_wall_deadline)
                }
            })
    }

    fn alloc_invocation_id(&mut self) -> u64 {
        let next = self.next_invocation_id.wrapping_add(1);
        self.next_invocation_id = if next == 0 { 1 } else { next };
        self.next_invocation_id
    }

    fn alloc_unregister_waiter_id(&mut self) -> u64 {
        let next = self.next_unregister_waiter_id.wrapping_add(1);
        self.next_unregister_waiter_id = if next == 0 { 1 } else { next };
        self.next_unregister_waiter_id
    }
}

struct TaskWakeState {
    woken: AtomicBool,
    driver: Arc<DriverInner>,
}

impl Wake for TaskWakeState {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if let Ok(state) = self.driver.mu.lock() {
            self.woken.store(true, Ordering::Release);
            self.driver.cv.notify_one();
            drop(state);
        }
    }
}

struct DriverTask {
    core: Arc<Core>,
    listener_id: ListenerId,
    fut: BoxFuture<'static, ()>,
    wake_state: Arc<TaskWakeState>,
}

#[derive(Default)]
struct DriverState {
    tasks: VecDeque<DriverTask>,
    shutdown: bool,
}

struct DriverInner {
    mu: Mutex<DriverState>,
    cv: Condvar,
}

impl DriverInner {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            mu: Mutex::new(DriverState::default()),
            cv: Condvar::new(),
        })
    }
}

fn driver_loop(inner: Arc<DriverInner>) {
    loop {
        let task = {
            let Ok(mut state) = inner.mu.lock() else {
                return;
            };
            loop {
                if state.shutdown {
                    let abandoned = std::mem::take(&mut state.tasks);
                    drop(state);
                    drop(abandoned);
                    return;
                }
                if let Some(pos) = state
                    .tasks
                    .iter()
                    .position(|t| t.wake_state.woken.load(Ordering::Acquire))
                    && let Some(task) = state.tasks.remove(pos)
                {
                    task.wake_state.woken.store(false, Ordering::Release);
                    break task;
                }
                let Ok(next) = inner.cv.wait(state) else {
                    return;
                };
                state = next;
            }
        };

        let mut task = task;
        let waker = Waker::from(Arc::clone(&task.wake_state));
        let mut cx = Context::from_waker(&waker);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            task.fut.as_mut().poll(&mut cx)
        }));
        match outcome {
            Ok(Poll::Ready(())) => {
                drop(task);
            }
            Ok(Poll::Pending) => {
                let Ok(mut state) = inner.mu.lock() else {
                    drop(task);
                    return;
                };
                state.tasks.push_back(task);
            }
            Err(_) => {
                // Isolate panicking listener callbacks: drop only this task so its running guard
                // and completion tracker release cleanly while the driver stays alive for other
                // listeners (and any queued messages behind the panicked invocation).
                let DriverTask {
                    core,
                    listener_id,
                    fut,
                    wake_state,
                } = task;
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    drop(fut);
                }));
                drop(wake_state);
                while !inner.mu.lock().map(|state| state.shutdown).unwrap_or(true) {
                    let Some((guard, (reg, msg, delivery))) =
                        claim_push_registration(&core, listener_id)
                    else {
                        break;
                    };
                    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        drive_claimed_push(Arc::clone(&core), guard, reg, msg, delivery);
                    }));
                    if res.is_ok() {
                        break;
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct DriverSlot {
    inner: Option<Arc<DriverInner>>,
    thread: Option<thread::JoinHandle<()>>,
    shutdown: bool,
}

impl fmt::Debug for DriverSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriverSlot")
            .field("active", &self.thread.is_some())
            .field("shutdown", &self.shutdown)
            .finish()
    }
}

#[derive(Debug)]
struct Core {
    id: TransportId,
    config: TransportConfig,
    local_authority: LocalAuthority,
    clock: TransportClock,
    wall_clock: TransportWallClock,
    state: Mutex<State>,
    listener_cv: Condvar,
    rpc_cv: Condvar,
    driver: Mutex<DriverSlot>,
}

impl Core {
    fn lock_state(&self) -> Result<MutexGuard<'_, State>, TransportError> {
        self.state.lock().map_err(|_| TransportError::Poisoned)
    }

    fn sample_clocks_locked(
        &self,
        state: &mut State,
        need_wall: bool,
    ) -> Result<ClockSample, TransportError> {
        let tick = self
            .clock
            .tick_ms()
            .ok_or(TransportError::ClockUnavailable)?;
        if let Some(prev) = state.last_tick_ms
            && tick < prev
        {
            return Err(TransportError::ClockUnavailable);
        }
        let wall_ms = self
            .wall_clock
            .sample(need_wall || state.has_wall_deadlines())?;
        state.last_tick_ms = Some(tick);
        Ok(ClockSample {
            mono_ms: tick,
            wall_ms,
        })
    }

    fn ensure_driver_inner(&self) -> Option<Arc<DriverInner>> {
        let mut slot = self.driver.lock().ok()?;
        if slot.shutdown {
            return None;
        }
        if let Some(inner) = &slot.inner {
            return Some(Arc::clone(inner));
        }
        let inner = DriverInner::new();
        slot.inner = Some(Arc::clone(&inner));
        Some(inner)
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "lazy transport-owned async driver thread preserves accepted callbacks after SendFuture drop"
    )]
    fn spawn_driver_task(&self, task: DriverTask) {
        let Ok(mut slot) = self.driver.lock() else {
            return;
        };
        if slot.shutdown {
            drop(slot);
            drop(task);
            return;
        }
        let inner = match &slot.inner {
            Some(existing) => Arc::clone(existing),
            None => {
                let created = DriverInner::new();
                slot.inner = Some(Arc::clone(&created));
                created
            }
        };
        if let Ok(mut dstate) = inner.mu.lock() {
            dstate.tasks.push_back(task);
            inner.cv.notify_one();
        }
        if slot.thread.is_none() {
            let worker_inner = Arc::clone(&inner);
            slot.thread = Some(thread::spawn(move || driver_loop(worker_inner)));
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "avoid self-join in driver shutdown if last transport handle drops inside a callback"
    )]
    fn shutdown_driver(&self) {
        let handle = if let Ok(mut slot) = self.driver.lock() {
            slot.shutdown = true;
            if let Some(inner) = &slot.inner
                && let Ok(mut dstate) = inner.mu.lock()
            {
                dstate.shutdown = true;
                inner.cv.notify_all();
            }
            slot.thread.take()
        } else {
            None
        };
        if let Some(h) = handle
            && h.thread().id() != thread::current().id()
        {
            let _ = h.join();
        }
    }
}

/// External transport lifetime anchor; dropping the last `Arc<Shared>` joins the lazy async
/// driver thread cleanly because driver tasks hold only `Arc<Core>`.
#[derive(Debug)]
struct Shared {
    core: Arc<Core>,
}

impl Shared {
    fn lock_state(&self) -> Result<MutexGuard<'_, State>, TransportError> {
        self.core.lock_state()
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.core.shutdown_driver();
    }
}

struct UnregisterFuture {
    core: Arc<Core>,
    id: ListenerId,
    waiter_id: Option<u64>,
    completed: bool,
}

impl Future for UnregisterFuture {
    type Output = Result<(), UStatus>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        if this.completed {
            return Poll::Ready(Err(UStatus::from_code(UCode::NotFound)));
        }

        let (outcome, removed_slot, dropped_owed, wake_list) = {
            let mut state = match this.core.lock_state() {
                Ok(guard) => guard,
                Err(err) => {
                    this.completed = true;
                    return Poll::Ready(Err(UStatus::from(err)));
                }
            };
            let Some(pos) = state.listeners.iter().position(|slot| {
                slot.id == this.id && matches!(slot.sink, ListenerSink::Push { .. })
            }) else {
                this.completed = true;
                return Poll::Ready(Err(UStatus::from_code(UCode::NotFound)));
            };

            let refs = match state.listeners.get(pos) {
                Some(ListenerSlot {
                    sink: ListenerSink::Push { refs, .. },
                    ..
                }) => *refs,
                _ => {
                    this.completed = true;
                    return Poll::Ready(Err(UStatus::from_code(UCode::NotFound)));
                }
            };
            if refs > 1 {
                if let Some(ListenerSlot {
                    sink: ListenerSink::Push { refs, .. },
                    ..
                }) = state.listeners.get_mut(pos)
                {
                    *refs = refs.saturating_sub(1);
                }
                this.completed = true;
                return Poll::Ready(Ok(()));
            }

            let wait_id = match this.waiter_id {
                Some(id) => id,
                None => {
                    let id = state.alloc_unregister_waiter_id();
                    this.waiter_id = Some(id);
                    id
                }
            };

            let mut dropped_owed = VecDeque::new();
            let mut wake_list = Vec::new();
            let mut remove_slot = false;

            if let Some(ListenerSlot {
                sink:
                    ListenerSink::Push {
                        draining,
                        owed,
                        running_invocation,
                        unregister_wakers,
                        ..
                    },
                ..
            }) = state.listeners.get_mut(pos)
            {
                // Close admission synchronously and cancel queued work for this generation.
                *draining = true;
                dropped_owed = std::mem::take(owed);

                let blocked = running_invocation
                    .is_some_and(|inv_id| !is_top_callback(this.core.id, this.id, inv_id));
                if blocked {
                    if let Some((_, existing)) = unregister_wakers
                        .iter_mut()
                        .find(|(wid, _)| *wid == wait_id)
                    {
                        existing.clone_from(cx.waker());
                    } else {
                        unregister_wakers.push((wait_id, cx.waker().clone()));
                    }
                } else {
                    wake_list = std::mem::take(unregister_wakers);
                    remove_slot = true;
                }
            }

            if remove_slot {
                let removed = state.listeners.swap_remove(pos);
                this.completed = true;
                (Poll::Ready(Ok(())), Some(removed), dropped_owed, wake_list)
            } else {
                (Poll::Pending, None, dropped_owed, wake_list)
            }
        };

        drop(removed_slot);
        drop(dropped_owed);
        for (_, waker) in wake_list {
            waker.wake();
        }
        outcome
    }
}

impl Drop for UnregisterFuture {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let Some(wid) = self.waiter_id else {
            return;
        };
        if let Ok(mut state) = self.core.state.lock()
            && let Some(slot) = state.listeners.iter_mut().find(|slot| slot.id == self.id)
            && let ListenerSink::Push {
                unregister_wakers, ..
            } = &mut slot.sink
        {
            unregister_wakers.retain(|(id, _)| *id != wid);
        }
    }
}

impl ListenerHandle for Shared {
    fn revoke(&self, id: ListenerId) -> Result<(), UStatus> {
        let (removed_slot, dropped_owed, wake_list) =
            {
                let mut state = self.core.lock_state().map_err(UStatus::from)?;
                let Some(pos) = state.listeners.iter().position(|slot| {
                    slot.id == id && matches!(slot.sink, ListenerSink::Push { .. })
                }) else {
                    return Err(UStatus::from_code(UCode::NotFound));
                };
                let mut remove_slot = false;
                let mut dropped_owed = VecDeque::new();
                let mut wake_list = Vec::new();
                if let Some(slot) = state.listeners.get_mut(pos)
                    && let ListenerSink::Push {
                        refs,
                        draining,
                        owed,
                        unregister_wakers,
                        ..
                    } = &mut slot.sink
                {
                    *refs = refs.saturating_sub(1);
                    if *refs == 0 {
                        *draining = true;
                        dropped_owed = std::mem::take(owed);
                        wake_list = std::mem::take(unregister_wakers);
                        remove_slot = true;
                    }
                }
                let removed = if remove_slot {
                    Some(state.listeners.swap_remove(pos))
                } else {
                    None
                };
                (removed, dropped_owed, wake_list)
            };
        drop(removed_slot);
        drop(dropped_owed);
        for (_, waker) in wake_list {
            waker.wake();
        }
        Ok(())
    }

    fn unregister(&self, id: ListenerId) -> BoxFuture<'_, Result<(), UStatus>> {
        Box::pin(UnregisterFuture {
            core: Arc::clone(&self.core),
            id,
            waiter_id: None,
            completed: false,
        })
    }
}

/// Bounded in-memory uProtocol loopback transport with on-demand allocation.
///
/// Implements [`up_rust::UTransport`] and [`up_rust::TransportIdentity`] for standard SDK callers
/// alongside direct synchronous loopback helpers.
///
/// ```
/// use up_transport_inmemory::{
///     EncodingId, InMemoryTransport, TransportConfig, UAttributes, UMessage, UUID, UUri,
/// };
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let transport = InMemoryTransport::new(TransportConfig::default());
/// let topic: UUri = "/1/1/1/8001".parse()?;
/// let (guard, rx) = transport.register_listener(&topic, None)?;
/// let id = UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0001);
/// let attrs = UAttributes::publish(id, topic.clone())?.with_encoding(EncodingId(1));
/// transport.publish(UMessage::from_parts(attrs, Some(b"ok".to_vec()))?)?;
/// assert_eq!(rx.recv()?.try_payload()?, Some(&b"ok"[..]));
/// guard.revoke()?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
#[must_use]
pub struct InMemoryTransport {
    shared: Arc<Shared>,
}

impl InMemoryTransport {
    /// Creates a new transport with an unnamed local authority, the default [`StdMonotonicClock`],
    /// the host wall clock (`SystemWallClock`) for UUIDv7 creation-time TTL enforcement, and empty
    /// tables.
    pub fn new(config: TransportConfig) -> Self {
        Self::with_local_authority(config, LocalAuthority::unnamed())
    }

    /// Creates a new transport bound to a validated [`LocalAuthority`], the default
    /// [`StdMonotonicClock`], the host wall clock (`SystemWallClock`) for UUIDv7 creation-time
    /// TTL enforcement, and empty tables.
    pub fn with_local_authority(config: TransportConfig, local_authority: LocalAuthority) -> Self {
        Self::from_parts(
            config,
            local_authority,
            TransportClock::System(StdMonotonicClock::new()),
            TransportWallClock::System(SystemWallClock),
        )
    }

    /// Creates a new transport with an unnamed local authority and an injected [`MonotonicClock`].
    ///
    /// Monotonic-only virtual-time mode: TTLs anchor at admission on `clock` without reading the
    /// host wall clock. Use [`Self::with_clocks`] when testing UUIDv7 creation-time TTLs
    /// deterministically. When driving a manual or virtual clock alongside blocked receivers or
    /// RPC waiters, call [`Self::sweep_expired`] after advancing `clock` so parked callers
    /// re-check deadlines immediately.
    pub fn with_clock(config: TransportConfig, clock: Arc<dyn MonotonicClock>) -> Self {
        Self::with_local_authority_and_clock(config, LocalAuthority::unnamed(), clock)
    }

    /// Creates a new transport bound to a validated [`LocalAuthority`] and an injected
    /// [`MonotonicClock`] (monotonic-only virtual-time mode).
    pub fn with_local_authority_and_clock(
        config: TransportConfig,
        local_authority: LocalAuthority,
        clock: Arc<dyn MonotonicClock>,
    ) -> Self {
        Self::from_parts(
            config,
            local_authority,
            TransportClock::Custom(clock),
            TransportWallClock::None,
        )
    }

    /// Creates a new transport with an unnamed local authority and injected [`MonotonicClock`]
    /// and [`WallClock`] providers.
    ///
    /// The monotonic clock bounds local wait intervals and anchors remaining budgets; the wall
    /// clock enforces original UUIDv7 creation-time TTLs (`id.created_at() + ttl`) at admission,
    /// dequeue, and every fan-out callback without restarting TTLs.
    pub fn with_clocks(
        config: TransportConfig,
        clock: Arc<dyn MonotonicClock>,
        wall_clock: Arc<dyn WallClock>,
    ) -> Self {
        Self::from_parts(
            config,
            LocalAuthority::unnamed(),
            TransportClock::Custom(clock),
            TransportWallClock::Custom(wall_clock),
        )
    }

    fn from_parts(
        config: TransportConfig,
        local_authority: LocalAuthority,
        clock: TransportClock,
        wall_clock: TransportWallClock,
    ) -> Self {
        let id = TransportId::try_issue().unwrap_or(TransportId(0));
        let core = Arc::new(Core {
            id,
            config,
            local_authority,
            clock,
            wall_clock,
            state: Mutex::new(State::default()),
            listener_cv: Condvar::new(),
            rpc_cv: Condvar::new(),
            driver: Mutex::new(DriverSlot::default()),
        });
        Self {
            shared: Arc::new(Shared { core }),
        }
    }

    /// Returns the configured bounds.
    pub fn config(&self) -> TransportConfig {
        self.shared.core.config
    }

    /// Borrows the transport's validated local device authority.
    #[must_use]
    pub fn local_authority(&self) -> &LocalAuthority {
        &self.shared.core.local_authority
    }

    /// Returns the current number of active listeners (both synchronous queue listeners and
    /// [`UTransport`] push listeners).
    ///
    /// # Errors
    ///
    /// [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn listener_count(&self) -> Result<usize, TransportError> {
        Ok(self.shared.lock_state()?.listeners.len())
    }

    /// Returns the current number of live (unexpired) pending RPC waiters.
    ///
    /// # Errors
    ///
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn pending_rpc_count(&self) -> Result<usize, TransportError> {
        let mut state = self.shared.lock_state()?;
        let now = self.shared.core.sample_clocks_locked(&mut state, false)?;
        let before = state.waiters.len();
        state.waiters.retain(|w| !w.deadline.is_expired(now));
        if state.waiters.len() < before {
            self.shared.core.rpc_cv.notify_all();
        }
        Ok(state.waiters.len())
    }

    /// Evicts expired pending RPC waiters, expired queued listener messages, and expired pull
    /// messages at the current clock sample, and wakes parked receivers and RPC waiters so they
    /// re-evaluate deadlines immediately.
    ///
    /// Returns the total number of expired entries evicted.
    ///
    /// # Errors
    ///
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn sweep_expired(&self) -> Result<usize, TransportError> {
        let (evicted, dropped) = {
            let mut state = self.shared.lock_state()?;
            let now = self.shared.core.sample_clocks_locked(&mut state, false)?;
            let mut evicted = 0usize;
            let mut dropped = Vec::new();

            let waiters_before = state.waiters.len();
            state.waiters.retain(|w| !w.deadline.is_expired(now));
            evicted = evicted.saturating_add(waiters_before.saturating_sub(state.waiters.len()));

            for slot in &mut state.listeners {
                match &mut slot.sink {
                    ListenerSink::Queue { queue, .. } => {
                        let before = queue.len();
                        drain_expired_into(queue, now, &mut dropped);
                        evicted = evicted.saturating_add(before.saturating_sub(queue.len()));
                    }
                    ListenerSink::Push { owed, .. } => {
                        let before = owed.len();
                        drain_expired_into(owed, now, &mut dropped);
                        evicted = evicted.saturating_add(before.saturating_sub(owed.len()));
                    }
                }
            }

            let pull_before = state.pull_queue.len();
            drain_expired_into(&mut state.pull_queue, now, &mut dropped);
            evicted = evicted.saturating_add(pull_before.saturating_sub(state.pull_queue.len()));

            self.shared.core.listener_cv.notify_all();
            self.shared.core.rpc_cv.notify_all();
            (evicted, dropped)
        };
        drop(dropped);
        Ok(evicted)
    }

    /// Registers a bounded synchronous queue listener, rejecting invalid filters, duplicates, and
    /// capacity overflow before performing any heap allocation.
    ///
    /// # Errors
    ///
    /// * [`TransportError::InvalidFilter`] if `source_filter` and `sink_filter` are not a valid
    ///   uProtocol [`MessageFilter`].
    /// * [`TransportError::DuplicateListener`] if an equivalent resolved queue listener filter is
    ///   already active.
    /// * [`TransportError::ListenerCapacityExceeded`] if [`TransportConfig::max_listeners`] is
    ///   reached or listener IDs are exhausted.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn register_listener(
        &self,
        source_filter: &UUri,
        sink_filter: Option<&UUri>,
    ) -> Result<(ListenerGuard, ListenerReceiver), TransportError> {
        let filter = MessageFilter::new(source_filter, sink_filter)
            .map_err(TransportError::InvalidFilter)?;
        let mut state = self.shared.lock_state()?;
        if state.listeners.iter().any(|slot| {
            matches!(slot.sink, ListenerSink::Queue { .. })
                && slot
                    .filter
                    .resolved_eq(&filter, &self.shared.core.local_authority)
        }) {
            return Err(TransportError::DuplicateListener);
        }
        if state.listeners.len() >= self.shared.core.config.max_listeners {
            return Err(TransportError::ListenerCapacityExceeded);
        }
        let id = ListenerId::try_issue().map_err(|_| TransportError::ListenerCapacityExceeded)?;

        try_reserve_bounded_vec(
            &mut state.listeners,
            self.shared.core.config.max_listeners,
            TransportError::ListenerCapacityExceeded,
        )?;
        state.listeners.push(ListenerSlot {
            id,
            filter,
            sink: ListenerSink::Queue {
                queue: VecDeque::new(),
                receiver_alive: true,
            },
        });

        Ok((
            ListenerGuard {
                shared: Arc::clone(&self.shared),
                id,
                active: true,
            },
            ListenerReceiver {
                shared: Arc::clone(&self.shared),
                id,
            },
        ))
    }

    /// Publishes a `Publish` message to all matching active listeners.
    ///
    /// Delivers to matching synchronous [`ListenerReceiver`] queues and matching [`UListener`]
    /// registrations (using [`UListener::try_on_receive`] with automatic async fallback to
    /// [`UListener::on_receive`]).
    ///
    /// # Errors
    ///
    /// * [`TransportError::PayloadTooLarge`] if payload exceeds [`TransportConfig::max_payload_bytes`].
    /// * [`TransportError::InvalidMessage`] if `msg` is not a valid `Publish` message or has an
    ///   unrepresentable TTL deadline.
    /// * [`TransportError::Expired`] if the message creation-time TTL has already elapsed.
    /// * [`TransportError::QueueFull`] if any matching listener queue is full (atomic: no partial
    ///   fan-out occurs).
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn publish(&self, msg: UMessage) -> Result<usize, TransportError> {
        self.deliver_uncorrelated(msg, UMessageType::Publish, false)
    }

    /// Sends a `Notification` message to all matching active listeners.
    ///
    /// Delivers to matching synchronous [`ListenerReceiver`] queues and matching [`UListener`]
    /// registrations (using [`UListener::try_on_receive`] with automatic async fallback to
    /// [`UListener::on_receive`]).
    ///
    /// # Errors
    ///
    /// * [`TransportError::PayloadTooLarge`] if payload exceeds [`TransportConfig::max_payload_bytes`].
    /// * [`TransportError::InvalidMessage`] if `msg` is not a valid `Notification` message.
    /// * [`TransportError::Expired`] if the message creation-time TTL has already elapsed.
    /// * [`TransportError::QueueFull`] if any matching listener queue is full (atomic).
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn send_notification(&self, msg: UMessage) -> Result<usize, TransportError> {
        self.deliver_uncorrelated(msg, UMessageType::Notification, true)
    }

    /// Sends an RPC `Request` and returns a single-response [`RpcWaiter`] correlated by request ID.
    ///
    /// # Errors
    ///
    /// * [`TransportError::PayloadTooLarge`] if payload exceeds [`TransportConfig::max_payload_bytes`].
    /// * [`TransportError::InvalidMessage`] if `msg` is not a concrete `Request` with positive TTL.
    /// * [`TransportError::Expired`] if the request creation-time TTL has already elapsed.
    /// * [`TransportError::DuplicateRequestId`] if an unexpired waiter already holds `msg.id()`.
    /// * [`TransportError::RpcCapacityExceeded`] if [`TransportConfig::max_pending_rpcs`] is reached.
    /// * [`TransportError::NoMatchingListener`] if no active listener matches the request.
    /// * [`TransportError::QueueFull`] if a matching listener queue is full.
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn send_request(&self, msg: UMessage) -> Result<RpcWaiter, TransportError> {
        self.validate_payload(&msg)?;
        let attrs = msg.attributes();
        if attrs.kind() != UMessageType::Request {
            return Err(TransportError::InvalidMessage("expected Request message"));
        }
        let Some(sink) = attrs.sink() else {
            return Err(TransportError::InvalidMessage(
                "Request message requires a sink",
            ));
        };
        if attrs.request_id().is_some() {
            return Err(TransportError::InvalidMessage(
                "Request message must not carry a reqid",
            ));
        }
        if attrs.source().is_wildcard() || sink.is_wildcard() {
            return Err(TransportError::InvalidMessage(
                "Request source and sink must be concrete URIs",
            ));
        }
        let ttl_ms = attrs.ttl();
        if ttl_ms == 0 {
            return Err(TransportError::InvalidMessage(
                "Request message requires a positive TTL",
            ));
        }
        let request_id = attrs.id();
        let expected_responder = sink.clone();
        let expected_caller = attrs.source().clone();

        let (push_ids, waiter_id, deadline, dropped_expired) = {
            let mut state = self.shared.lock_state()?;
            let now = self.shared.core.sample_clocks_locked(&mut state, true)?;
            let Some(deadline) = compute_optional_deadline(request_id, ttl_ms, now)? else {
                return Err(TransportError::InvalidMessage(
                    "Request message requires a positive TTL",
                ));
            };

            let before = state.waiters.len();
            state.waiters.retain(|w| !w.deadline.is_expired(now));
            if state.waiters.len() < before {
                self.shared.core.rpc_cv.notify_all();
            }

            if state.waiters.iter().any(|w| w.request_id == request_id) {
                return Err(TransportError::DuplicateRequestId);
            }
            if state.waiters.len() >= self.shared.core.config.max_pending_rpcs {
                return Err(TransportError::RpcCapacityExceeded);
            }

            let max_q = self.shared.core.config.max_queue_len;
            let mut dropped_expired = Vec::new();
            let (queue_matches, push_matches) = check_matching_listeners(
                &mut state.listeners,
                &self.shared.core.local_authority,
                attrs,
                now,
                max_q,
                &mut dropped_expired,
            )?;
            if queue_matches == 0 && push_matches == 0 {
                drop(state);
                drop(dropped_expired);
                return Err(TransportError::NoMatchingListener);
            }

            let waiter_id = state
                .next_waiter_id
                .checked_add(1)
                .ok_or(TransportError::RpcCapacityExceeded)?;
            try_reserve_bounded_vec(
                &mut state.waiters,
                self.shared.core.config.max_pending_rpcs,
                TransportError::RpcCapacityExceeded,
            )?;
            let push_ids = collect_push_ids(
                &state.listeners,
                &self.shared.core.local_authority,
                attrs,
                push_matches,
            )?;
            reserve_matching_queues(
                &mut state.listeners,
                &self.shared.core.local_authority,
                attrs,
                max_q,
            )?;

            state.next_waiter_id = waiter_id;
            state.waiters.push(RpcWaiterSlot {
                waiter_id,
                request_id,
                expected_responder,
                expected_caller,
                deadline,
                response: None,
            });

            let remaining_msg = enqueue_matching_queues(
                &mut state.listeners,
                &self.shared.core.local_authority,
                msg,
                Some(deadline),
                queue_matches,
                push_matches > 0,
            );
            if let Some(push_msg) = remaining_msg {
                enqueue_matching_pushes(
                    &mut state.listeners,
                    &self.shared.core.local_authority,
                    push_msg,
                    Some(deadline),
                    push_matches,
                    None,
                );
            }
            if queue_matches > 0 {
                self.shared.core.listener_cv.notify_all();
            }
            (push_ids, waiter_id, deadline, dropped_expired)
        };

        drop(dropped_expired);
        pump_push_registrations(&self.shared.core, &push_ids);

        Ok(RpcWaiter {
            shared: Arc::clone(&self.shared),
            waiter_id,
            request_id,
            deadline,
            completed: false,
        })
    }

    /// Correlates a single `Response` message to a live pending RPC request.
    ///
    /// Endpoints are resolved against [`Self::local_authority`] before comparison so local-alias
    /// URIs (`up:/...` vs `up://<local>/...`) correlate cleanly per uProtocol URI semantics.
    ///
    /// # Errors
    ///
    /// * [`TransportError::PayloadTooLarge`] if payload exceeds [`TransportConfig::max_payload_bytes`].
    /// * [`TransportError::InvalidMessage`] if `msg` is not a valid `Response` with sink and reqid.
    /// * [`TransportError::NoMatchingRequest`] if no pending RPC waiter matches `reqid`.
    /// * [`TransportError::Expired`] if the response or correlated request TTL has already elapsed.
    /// * [`TransportError::CorrelationMismatch`] if response endpoints do not match the request.
    /// * [`TransportError::DuplicateResponse`] if a response was already correlated for `reqid`.
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn send_response(&self, msg: UMessage) -> Result<(), TransportError> {
        self.validate_payload(&msg)?;
        let attrs = msg.attributes();
        if attrs.kind() != UMessageType::Response {
            return Err(TransportError::InvalidMessage("expected Response message"));
        }
        let Some(sink) = attrs.sink() else {
            return Err(TransportError::InvalidMessage(
                "Response message requires a sink",
            ));
        };
        let Some(reqid) = attrs.request_id() else {
            return Err(TransportError::InvalidMessage(
                "Response message requires a reqid",
            ));
        };

        let mut state = self.shared.lock_state()?;
        let now = self
            .shared
            .core
            .sample_clocks_locked(&mut state, attrs.ttl() > 0)?;
        let own_deadline = compute_optional_deadline(attrs.id(), attrs.ttl(), now)?;

        let Some(idx) = state.waiters.iter().position(|w| w.request_id == reqid) else {
            return Err(TransportError::NoMatchingRequest);
        };

        let is_expired = state
            .waiters
            .get(idx)
            .is_some_and(|w| w.deadline.is_expired(now));
        if is_expired {
            state.waiters.swap_remove(idx);
            self.shared.core.rpc_cv.notify_all();
            return Err(TransportError::Expired);
        }

        let Some(waiter) = state.waiters.get_mut(idx) else {
            return Err(TransportError::NoMatchingRequest);
        };
        if !uri_resolved_eq(
            attrs.source(),
            &waiter.expected_responder,
            &self.shared.core.local_authority,
        ) || !uri_resolved_eq(
            sink,
            &waiter.expected_caller,
            &self.shared.core.local_authority,
        ) {
            return Err(TransportError::CorrelationMismatch);
        }
        if waiter.response.is_some() {
            return Err(TransportError::DuplicateResponse);
        }

        let effective_deadline =
            own_deadline.map_or(waiter.deadline, |resp_dl| resp_dl.earlier(waiter.deadline));
        waiter.response = Some(QueuedMessage {
            message: msg,
            deadline: Some(effective_deadline),
            delivery: None,
        });
        self.shared.core.rpc_cv.notify_all();
        Ok(())
    }

    /// Convenience blocking RPC call: sends `msg` and waits up to its TTL for a fresh response.
    ///
    /// # Errors
    ///
    /// Any refusal from [`Self::send_request`] or [`RpcWaiter::recv`].
    pub fn call(&self, msg: UMessage) -> Result<UMessage, TransportError> {
        self.send_request(msg)?.recv()
    }

    fn validate_payload(&self, msg: &UMessage) -> Result<(), TransportError> {
        let len = msg
            .try_payload()
            .map_err(|_| TransportError::InvalidMessage("payload owner extent mismatch"))?
            .map_or(0, <[u8]>::len);
        let max = self.shared.core.config.max_payload_bytes;
        if len > max {
            return Err(TransportError::PayloadTooLarge { len, max });
        }
        Ok(())
    }

    fn deliver_uncorrelated(
        &self,
        msg: UMessage,
        expected_type: UMessageType,
        require_sink: bool,
    ) -> Result<usize, TransportError> {
        self.validate_payload(&msg)?;
        let attrs = msg.attributes();
        if attrs.kind() != expected_type {
            return Err(TransportError::InvalidMessage("unexpected message type"));
        }
        if require_sink && attrs.sink().is_none() {
            return Err(TransportError::InvalidMessage(
                "Notification message requires a sink",
            ));
        }
        if attrs.request_id().is_some() {
            return Err(TransportError::InvalidMessage(
                "uncorrelated message must not carry a reqid",
            ));
        }
        let (total_matches, push_ids, dropped_expired) = {
            let mut state = self.shared.lock_state()?;
            let now = self
                .shared
                .core
                .sample_clocks_locked(&mut state, attrs.ttl() > 0)?;
            let deadline = compute_optional_deadline(attrs.id(), attrs.ttl(), now)?;
            let max_q = self.shared.core.config.max_queue_len;
            let mut dropped_expired = Vec::new();
            let (queue_matches, push_matches) = check_matching_listeners(
                &mut state.listeners,
                &self.shared.core.local_authority,
                attrs,
                now,
                max_q,
                &mut dropped_expired,
            )?;
            if queue_matches == 0 && push_matches == 0 {
                drop(state);
                drop(dropped_expired);
                return Ok(0);
            }
            let push_ids = collect_push_ids(
                &state.listeners,
                &self.shared.core.local_authority,
                attrs,
                push_matches,
            )?;
            reserve_matching_queues(
                &mut state.listeners,
                &self.shared.core.local_authority,
                attrs,
                max_q,
            )?;
            let remaining_msg = enqueue_matching_queues(
                &mut state.listeners,
                &self.shared.core.local_authority,
                msg,
                deadline,
                queue_matches,
                push_matches > 0,
            );
            if let Some(push_msg) = remaining_msg {
                enqueue_matching_pushes(
                    &mut state.listeners,
                    &self.shared.core.local_authority,
                    push_msg,
                    deadline,
                    push_matches,
                    None,
                );
            }
            if queue_matches > 0 {
                self.shared.core.listener_cv.notify_all();
            }
            (
                queue_matches.saturating_add(push_matches),
                push_ids,
                dropped_expired,
            )
        };
        drop(dropped_expired);
        pump_push_registrations(&self.shared.core, &push_ids);
        Ok(total_matches)
    }

    fn admit_classic_send(
        &self,
        msg: UMessage,
        observed: &AtomicBool,
    ) -> Result<(Vec<ListenerId>, Option<Arc<DeliveryTracker>>), TransportError> {
        self.validate_payload(&msg)?;
        let attrs = msg.attributes();
        let has_payload = msg
            .try_payload()
            .map_err(|_| TransportError::InvalidMessage("payload owner extent mismatch"))?
            .is_some();
        if attrs.validate(has_payload).is_err() {
            return Err(TransportError::InvalidMessage("invalid message attributes"));
        }

        let (result, dropped_expired) = {
            let mut state = self.shared.lock_state()?;
            let now = self
                .shared
                .core
                .sample_clocks_locked(&mut state, attrs.ttl() > 0)?;
            let deadline = compute_optional_deadline(attrs.id(), attrs.ttl(), now)?;
            let max_q = self.shared.core.config.max_queue_len;

            // If this is a Response matching a pending sync RpcWaiter, validate correlation before
            // any state mutation so refusals remain strictly `Exposure::NotExposed`.
            let matched_waiter_idx = if attrs.kind() == UMessageType::Response {
                let Some(sink) = attrs.sink() else {
                    return Err(TransportError::InvalidMessage(
                        "Response message requires a sink",
                    ));
                };
                let Some(reqid) = attrs.request_id() else {
                    return Err(TransportError::InvalidMessage(
                        "Response message requires a reqid",
                    ));
                };
                if let Some(idx) = state.waiters.iter().position(|w| w.request_id == reqid) {
                    let is_expired = state
                        .waiters
                        .get(idx)
                        .is_some_and(|w| w.deadline.is_expired(now));
                    if is_expired {
                        state.waiters.swap_remove(idx);
                        self.shared.core.rpc_cv.notify_all();
                        return Err(TransportError::Expired);
                    }
                    if let Some(waiter) = state.waiters.get(idx) {
                        if !uri_resolved_eq(
                            attrs.source(),
                            &waiter.expected_responder,
                            &self.shared.core.local_authority,
                        ) || !uri_resolved_eq(
                            sink,
                            &waiter.expected_caller,
                            &self.shared.core.local_authority,
                        ) {
                            return Err(TransportError::CorrelationMismatch);
                        }
                        if waiter.response.is_some() {
                            return Err(TransportError::DuplicateResponse);
                        }
                    }
                    Some(idx)
                } else {
                    None
                }
            } else {
                None
            };

            let mut dropped_expired = Vec::new();
            let (queue_matches, push_matches) = check_matching_listeners(
                &mut state.listeners,
                &self.shared.core.local_authority,
                attrs,
                now,
                max_q,
                &mut dropped_expired,
            )?;

            if queue_matches == 0 && push_matches == 0 && matched_waiter_idx.is_none() {
                drain_expired_into(&mut state.pull_queue, now, &mut dropped_expired);
                if state.pull_queue.len() >= max_q {
                    drop(state);
                    drop(dropped_expired);
                    return Err(TransportError::QueueFull);
                }
                if let Err(err) = try_reserve_bounded_deque(
                    &mut state.pull_queue,
                    max_q,
                    TransportError::QueueFull,
                ) {
                    drop(state);
                    drop(dropped_expired);
                    return Err(err);
                }
                observed.store(true, Ordering::Release);
                state.pull_queue.push_back(QueuedMessage {
                    message: msg,
                    deadline,
                    delivery: None,
                });
                (Ok((Vec::new(), None)), dropped_expired)
            } else {
                let push_ids = match collect_push_ids(
                    &state.listeners,
                    &self.shared.core.local_authority,
                    attrs,
                    push_matches,
                ) {
                    Ok(ids) => ids,
                    Err(err) => {
                        drop(state);
                        drop(dropped_expired);
                        return Err(err);
                    }
                };
                if let Err(err) = reserve_matching_queues(
                    &mut state.listeners,
                    &self.shared.core.local_authority,
                    attrs,
                    max_q,
                ) {
                    drop(state);
                    drop(dropped_expired);
                    return Err(err);
                }

                // Linearization point: every allocation and capacity check succeeded.
                // Enqueue atomically into every matching listener's owed/receive queue so
                // dropping `SendFuture` after acceptance never loses accepted work.
                observed.store(true, Ordering::Release);

                let tracker = (push_matches > 0).then(DeliveryTracker::new);
                let mut msg_opt = Some(msg);
                if let Some(idx) = matched_waiter_idx
                    && let Some(waiter) = state.waiters.get_mut(idx)
                {
                    let needs_more = queue_matches > 0 || push_matches > 0;
                    let for_waiter = if needs_more {
                        msg_opt.clone()
                    } else {
                        msg_opt.take()
                    };
                    if let Some(waiter_msg) = for_waiter {
                        let effective_deadline = deadline
                            .map_or(waiter.deadline, |resp_dl| resp_dl.earlier(waiter.deadline));
                        waiter.response = Some(QueuedMessage {
                            message: waiter_msg,
                            deadline: Some(effective_deadline),
                            delivery: None,
                        });
                        self.shared.core.rpc_cv.notify_all();
                    }
                }

                if let Some(m) = msg_opt {
                    let msg_for_push = enqueue_matching_queues(
                        &mut state.listeners,
                        &self.shared.core.local_authority,
                        m,
                        deadline,
                        queue_matches,
                        push_matches > 0,
                    );
                    if let Some(pm) = msg_for_push {
                        enqueue_matching_pushes(
                            &mut state.listeners,
                            &self.shared.core.local_authority,
                            pm,
                            deadline,
                            push_matches,
                            tracker.as_ref(),
                        );
                    }
                }
                if queue_matches > 0 {
                    self.shared.core.listener_cv.notify_all();
                }
                (Ok((push_ids, tracker)), dropped_expired)
            }
        };

        drop(dropped_expired);
        result
    }

    fn send_classic<'a, T>(transport: T, message: UMessage) -> SendFuture<'a>
    where
        T: Deref<Target = Self> + Send + Unpin + 'a,
    {
        let exposed = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&exposed);
        SendFuture::new(
            Box::pin(ClassicSendFuture {
                transport: Some(transport),
                message: Some(message),
                observed,
                tracker: None,
                done: false,
            }),
            exposed,
        )
    }
}

struct ClassicSendFuture<T> {
    transport: Option<T>,
    message: Option<UMessage>,
    observed: Arc<AtomicBool>,
    tracker: Option<Arc<DeliveryTracker>>,
    done: bool,
}

impl<T> Future for ClassicSendFuture<T>
where
    T: Deref<Target = InMemoryTransport> + Send + Unpin,
{
    type Output = Result<(), CommitError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        if this.done {
            return Poll::Ready(Ok(()));
        }

        if let Some(msg) = this.message.take() {
            let (core, push_ids, tracker) = {
                let Some(transport) = this.transport.as_ref() else {
                    this.done = true;
                    return Poll::Ready(Ok(()));
                };
                let core = Arc::clone(&transport.shared.core);
                match transport.admit_classic_send(msg, &this.observed) {
                    Ok((push_ids, tracker)) => (core, push_ids, tracker),
                    Err(err) => {
                        this.transport = None;
                        this.done = true;
                        return Poll::Ready(Err(CommitError::not_exposed(UStatus::from(err))));
                    }
                }
            };
            pump_push_registrations(&core, &push_ids);

            // Per `UTransport::send`, a send invoked from inside any listener callback completes as
            // soon as the message is accepted so nested sends (including cross-transport cycles)
            // never deadlock on an active callback.
            if is_in_any_callback() {
                this.transport = None;
                this.done = true;
                return Poll::Ready(Ok(()));
            }
            this.tracker = tracker;
        }

        if let Some(tracker) = &this.tracker {
            match tracker.poll_complete(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(err) => {
                    this.tracker = None;
                    if let Some(err) = err {
                        this.transport = None;
                        this.done = true;
                        let commit_err =
                            CommitError::try_new(UStatus::from(err), Exposure::Uncertain)
                                .unwrap_or_else(CommitError::not_exposed);
                        return Poll::Ready(Err(commit_err));
                    }
                }
            }
        }
        this.transport = None;
        this.done = true;
        Poll::Ready(Ok(()))
    }
}

impl TransportIdentity for InMemoryTransport {
    fn transport_id(&self) -> TransportId {
        self.shared.core.id
    }
}

impl UTransport for InMemoryTransport {
    fn send(&self, message: UMessage) -> SendFuture<'_> {
        Self::send_classic(self, message)
    }

    fn send_owned(self: Arc<Self>, message: UMessage) -> SendFuture<'static> {
        Self::send_classic(self, message)
    }

    fn receive<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
    ) -> BoxFuture<'a, Result<UMessage, UStatus>> {
        Box::pin(async move {
            let filter = MessageFilter::new(source, sink)?;
            let (outcome, dropped) = {
                let mut state = self.shared.lock_state().map_err(UStatus::from)?;
                let now = self
                    .shared
                    .core
                    .sample_clocks_locked(&mut state, false)
                    .map_err(UStatus::from)?;
                let mut dropped = Vec::new();
                drain_expired_into(&mut state.pull_queue, now, &mut dropped);
                let pos = state.pull_queue.iter().position(|q| {
                    filter.accepts(&self.shared.core.local_authority, q.message.attributes())
                });
                let outcome = match pos.and_then(|idx| state.pull_queue.remove(idx)) {
                    Some(queued) => Ok(queued.message),
                    None => Err(UStatus::fail(UCode::NotFound, "no matching message queued")),
                };
                (outcome, dropped)
            };
            drop(dropped);
            outcome
        })
    }

    fn register_listener<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
        listener: Arc<dyn UListener>,
    ) -> BoxFuture<'a, Result<up_rust::ListenerGuard, UStatus>> {
        Box::pin(async move {
            let filter = MessageFilter::new(source, sink)?;
            let mut state = self.shared.lock_state().map_err(UStatus::from)?;
            if let Some(existing) = state.listeners.iter_mut().find(|slot| {
                slot.filter
                    .resolved_eq(&filter, &self.shared.core.local_authority)
                    && matches!(
                        &slot.sink,
                        ListenerSink::Push {
                            registration,
                            draining: false,
                            ..
                        } if Arc::ptr_eq(&registration.listener, &listener)
                    )
            }) {
                if let ListenerSink::Push { refs, .. } = &mut existing.sink {
                    *refs = refs
                        .checked_add(1)
                        .ok_or_else(|| UStatus::from(TransportError::ListenerCapacityExceeded))?;
                }
                let id = existing.id;
                return Ok(spi::listener_guard(
                    id,
                    Arc::clone(&self.shared) as Arc<dyn ListenerHandle>,
                ));
            }
            if state.listeners.len() >= self.shared.core.config.max_listeners {
                return Err(TransportError::ListenerCapacityExceeded.into());
            }
            let id = ListenerId::try_issue()?;
            try_reserve_bounded_vec(
                &mut state.listeners,
                self.shared.core.config.max_listeners,
                TransportError::ListenerCapacityExceeded,
            )
            .map_err(UStatus::from)?;
            state.listeners.push(ListenerSlot {
                id,
                filter,
                sink: ListenerSink::Push {
                    registration: Arc::new(PushRegistration { listener }),
                    refs: 1,
                    draining: false,
                    owed: VecDeque::new(),
                    running_invocation: None,
                    unregister_wakers: Vec::new(),
                },
            });
            Ok(spi::listener_guard(
                id,
                Arc::clone(&self.shared) as Arc<dyn ListenerHandle>,
            ))
        })
    }
}

/// RAII listener registration guard for synchronous [`InMemoryTransport::register_listener`].
/// Revoking or dropping unregisters the listener and wakes any parked [`ListenerReceiver`] cleanly.
#[derive(Debug)]
#[must_use = "dropping ListenerGuard immediately unregisters the listener"]
pub struct ListenerGuard {
    shared: Arc<Shared>,
    id: ListenerId,
    active: bool,
}

impl ListenerGuard {
    /// Returns the monotonic registration ID of this listener.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id.raw()
    }

    /// Explicitly revokes this listener and wakes any parked receiver.
    ///
    /// # Errors
    ///
    /// [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn revoke(mut self) -> Result<(), TransportError> {
        if !self.active {
            return Ok(());
        }
        let removed = {
            let mut state = self.shared.lock_state()?;
            self.active = false;
            let removed = remove_listener(&mut state, self.id);
            self.shared.core.listener_cv.notify_all();
            removed
        };
        drop(removed);
        Ok(())
    }
}

impl Drop for ListenerGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let removed = if let Ok(mut state) = self.shared.core.state.lock() {
            let removed = remove_listener(&mut state, self.id);
            self.shared.core.listener_cv.notify_all();
            removed
        } else {
            None
        };
        drop(removed);
    }
}

#[derive(Clone, Copy)]
enum WaitMode {
    Unbounded,
    Timeout(Duration),
}

/// Bounded message receiver paired with a [`ListenerGuard`].
#[derive(Debug)]
#[must_use]
pub struct ListenerReceiver {
    shared: Arc<Shared>,
    id: ListenerId,
}

impl ListenerReceiver {
    /// Attempts to dequeue the next fresh message without blocking, checking TTL before dequeue.
    ///
    /// # Errors
    ///
    /// * [`TransportError::ListenerClosed`] if the paired [`ListenerGuard`] was dropped or revoked.
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn try_recv(&self) -> Result<Option<UMessage>, TransportError> {
        let mut state = self.shared.lock_state()?;
        let now = self.shared.core.sample_clocks_locked(&mut state, false)?;
        poll_listener_locked(&mut state, self.id, now)
    }

    /// Blocks until a fresh message arrives or the paired [`ListenerGuard`] is dropped or revoked.
    ///
    /// # Errors
    ///
    /// * [`TransportError::ListenerClosed`] if the paired [`ListenerGuard`] was dropped or revoked.
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv(&self) -> Result<UMessage, TransportError> {
        self.recv_with_mode(WaitMode::Unbounded)
    }

    /// Blocks up to `timeout` until a fresh message arrives or the listener is revoked.
    ///
    /// Overflowing durations saturate to the largest representable finite millisecond deadline
    /// rather than downgrading to an unbounded wait.
    ///
    /// # Errors
    ///
    /// * [`TransportError::Timeout`] if `timeout` elapses before a fresh message arrives.
    /// * [`TransportError::ListenerClosed`] if the paired [`ListenerGuard`] was dropped or revoked.
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<UMessage, TransportError> {
        self.recv_with_mode(WaitMode::Timeout(timeout))
    }

    fn recv_with_mode(&self, mode: WaitMode) -> Result<UMessage, TransportError> {
        let mut state = self.shared.lock_state()?;
        let mut now = self.shared.core.sample_clocks_locked(&mut state, false)?;
        let deadline_ms = match mode {
            WaitMode::Unbounded => None,
            WaitMode::Timeout(timeout) => Some(saturating_deadline_ms(now.mono_ms, timeout)),
        };
        loop {
            if let Some(msg) = poll_listener_locked(&mut state, self.id, now)? {
                return Ok(msg);
            }
            state = match deadline_ms {
                None => {
                    state.parked_receivers = state.parked_receivers.saturating_add(1);
                    let mut next = self
                        .shared
                        .core
                        .listener_cv
                        .wait(state)
                        .map_err(|_| TransportError::Poisoned)?;
                    next.parked_receivers = next.parked_receivers.saturating_sub(1);
                    next
                }
                Some(dl) if now.mono_ms >= dl => return Err(TransportError::Timeout),
                Some(dl) => {
                    let remaining = Duration::from_millis(dl.saturating_sub(now.mono_ms));
                    state.parked_receivers = state.parked_receivers.saturating_add(1);
                    let mut next = wait_timeout(&self.shared.core.listener_cv, state, remaining)?;
                    next.parked_receivers = next.parked_receivers.saturating_sub(1);
                    next
                }
            };
            now = self.shared.core.sample_clocks_locked(&mut state, false)?;
        }
    }
}

impl Drop for ListenerReceiver {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.core.state.lock()
            && let Some(slot) = state.listeners.iter_mut().find(|slot| slot.id == self.id)
            && let ListenerSink::Queue {
                queue,
                receiver_alive,
            } = &mut slot.sink
        {
            *receiver_alive = false;
            queue.clear();
        }
    }
}

/// Single-response RPC correlation handle enforcing monotonic waiter isolation and TTL freshness
/// before dequeue.
#[derive(Debug)]
#[must_use]
pub struct RpcWaiter {
    shared: Arc<Shared>,
    waiter_id: u64,
    request_id: UUID,
    deadline: MessageDeadline,
    completed: bool,
}

impl RpcWaiter {
    /// Returns the correlated request [`UUID`].
    pub const fn request_id(&self) -> UUID {
        self.request_id
    }

    /// Polls for a correlated response without blocking, checking TTL freshness before dequeue.
    ///
    /// # Errors
    ///
    /// * [`TransportError::Expired`] if the request or response TTL has elapsed.
    /// * [`TransportError::AlreadyCompleted`] if this waiter already returned or expired.
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn try_recv(&mut self) -> Result<Option<UMessage>, TransportError> {
        if self.completed {
            return Err(TransportError::AlreadyCompleted);
        }
        let mut state = self.shared.lock_state()?;
        let now = self
            .shared
            .core
            .sample_clocks_locked(&mut state, self.deadline.wall_ms.is_some())?;
        poll_waiter_state(
            &mut state,
            self.waiter_id,
            self.deadline,
            now,
            &mut self.completed,
        )
    }

    /// Waits up to the request TTL for a fresh correlated response.
    ///
    /// # Errors
    ///
    /// * [`TransportError::Expired`] if the request or response TTL elapses before dequeue.
    /// * [`TransportError::AlreadyCompleted`] if this waiter already completed.
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv(mut self) -> Result<UMessage, TransportError> {
        self.recv_with_timeout(None)
    }

    /// Waits up to `min(timeout, remaining TTL)` for a fresh correlated response.
    ///
    /// # Errors
    ///
    /// * [`TransportError::Timeout`] if `timeout` elapses before the request TTL expires.
    /// * [`TransportError::Expired`] if the request or response TTL elapses before dequeue.
    /// * [`TransportError::AlreadyCompleted`] if this waiter already completed.
    /// * [`TransportError::ClockUnavailable`] if the monotonic or wall clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<UMessage, TransportError> {
        self.recv_with_timeout(Some(timeout))
    }

    fn recv_with_timeout(&mut self, timeout: Option<Duration>) -> Result<UMessage, TransportError> {
        if self.completed {
            return Err(TransportError::AlreadyCompleted);
        }
        let need_wall = self.deadline.wall_ms.is_some();
        let mut state = self.shared.lock_state()?;
        let mut now = self
            .shared
            .core
            .sample_clocks_locked(&mut state, need_wall)?;
        let timeout_deadline_ms =
            timeout.map(|duration| saturating_deadline_ms(now.mono_ms, duration));
        // Inclusive TTL (`now == deadline` stays live) expires at `deadline + 1 ms`.
        let expiry_wake_ms = self.deadline.mono_ms.saturating_add(1);
        loop {
            if let Some(msg) = poll_waiter_state(
                &mut state,
                self.waiter_id,
                self.deadline,
                now,
                &mut self.completed,
            )? {
                return Ok(msg);
            }
            if let Some(timeout_dl) = timeout_deadline_ms
                && now.mono_ms >= timeout_dl
            {
                return Err(TransportError::Timeout);
            }
            let target_ms = match timeout_deadline_ms {
                Some(timeout_dl) => timeout_dl.min(expiry_wake_ms),
                None => expiry_wake_ms,
            };
            let remaining = if target_ms > now.mono_ms {
                Duration::from_millis(target_ms.saturating_sub(now.mono_ms))
            } else {
                MAX_CV_WAIT_SLICE
            };
            state.parked_waiters = state.parked_waiters.saturating_add(1);
            let mut next = wait_timeout(&self.shared.core.rpc_cv, state, remaining)?;
            next.parked_waiters = next.parked_waiters.saturating_sub(1);
            state = next;
            now = self
                .shared
                .core
                .sample_clocks_locked(&mut state, need_wall)?;
        }
    }
}

impl Drop for RpcWaiter {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        self.completed = true;
        if let Ok(mut state) = self.shared.core.state.lock()
            && remove_waiter(&mut state, self.waiter_id)
        {
            self.shared.core.rpc_cv.notify_all();
        }
    }
}

fn compute_optional_deadline(
    id: UUID,
    ttl_ms: u32,
    now: ClockSample,
) -> Result<Option<MessageDeadline>, TransportError> {
    if ttl_ms == 0 {
        return Ok(None);
    }
    let ttl_u64 = u64::from(ttl_ms);
    if let Some(wall_now) = now.wall_ms {
        let Some(created) = id.created_at() else {
            return Err(TransportError::Expired);
        };
        let wall_end = created
            .as_millis()
            .checked_add(ttl_u64)
            .ok_or(TransportError::InvalidMessage("TTL overflow"))?;
        if wall_now > wall_end {
            return Err(TransportError::Expired);
        }
        let remaining_ms = wall_end.saturating_sub(wall_now).min(ttl_u64);
        let mono_ms = now
            .mono_ms
            .checked_add(remaining_ms)
            .ok_or(TransportError::InvalidMessage("TTL overflow"))?;
        Ok(Some(MessageDeadline {
            mono_ms,
            wall_ms: Some(wall_end),
        }))
    } else {
        let mono_ms = now
            .mono_ms
            .checked_add(ttl_u64)
            .ok_or(TransportError::InvalidMessage("TTL overflow"))?;
        Ok(Some(MessageDeadline {
            mono_ms,
            wall_ms: None,
        }))
    }
}

fn drain_expired_into(
    queue: &mut VecDeque<QueuedMessage>,
    now: ClockSample,
    dropped: &mut Vec<QueuedMessage>,
) {
    let mut idx = 0usize;
    while idx < queue.len() {
        let expired = queue.get(idx).is_some_and(|q| q.is_expired(now));
        if expired {
            if let Some(item) = queue.remove(idx) {
                dropped.push(item);
            }
        } else {
            idx = idx.saturating_add(1);
        }
    }
}

fn check_matching_listeners(
    listeners: &mut [ListenerSlot],
    local: &LocalAuthority,
    attrs: &UAttributes,
    now: ClockSample,
    max_queue_len: usize,
    dropped_expired: &mut Vec<QueuedMessage>,
) -> Result<(usize, usize), TransportError> {
    let mut queue_matches = 0usize;
    let mut push_matches = 0usize;
    for slot in listeners.iter_mut() {
        if !slot.filter.accepts(local, attrs) {
            continue;
        }
        match &mut slot.sink {
            ListenerSink::Queue {
                queue,
                receiver_alive,
            } => {
                if *receiver_alive {
                    drain_expired_into(queue, now, dropped_expired);
                    if queue.len() >= max_queue_len {
                        return Err(TransportError::QueueFull);
                    }
                    queue_matches = queue_matches
                        .checked_add(1)
                        .ok_or(TransportError::ListenerCapacityExceeded)?;
                }
            }
            ListenerSink::Push { draining, owed, .. } => {
                if *draining {
                    continue;
                }
                drain_expired_into(owed, now, dropped_expired);
                if owed.len() >= max_queue_len {
                    return Err(TransportError::QueueFull);
                }
                push_matches = push_matches
                    .checked_add(1)
                    .ok_or(TransportError::ListenerCapacityExceeded)?;
            }
        }
    }
    Ok((queue_matches, push_matches))
}

fn collect_push_ids(
    listeners: &[ListenerSlot],
    local: &LocalAuthority,
    attrs: &UAttributes,
    push_matches: usize,
) -> Result<Vec<ListenerId>, TransportError> {
    if push_matches == 0 {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    ids.try_reserve_exact(push_matches)
        .map_err(|_| TransportError::ListenerCapacityExceeded)?;
    for slot in listeners {
        if matches!(
            slot.sink,
            ListenerSink::Push {
                draining: false,
                ..
            }
        ) && slot.filter.accepts(local, attrs)
        {
            ids.push(slot.id);
        }
    }
    Ok(ids)
}

fn reserve_matching_queues(
    listeners: &mut [ListenerSlot],
    local: &LocalAuthority,
    attrs: &UAttributes,
    max_queue_len: usize,
) -> Result<(), TransportError> {
    for slot in listeners.iter_mut() {
        if !slot.filter.accepts(local, attrs) {
            continue;
        }
        match &mut slot.sink {
            ListenerSink::Queue {
                queue,
                receiver_alive,
            } => {
                if *receiver_alive {
                    try_reserve_bounded_deque(queue, max_queue_len, TransportError::QueueFull)?;
                }
            }
            ListenerSink::Push { draining, owed, .. } => {
                if !*draining {
                    try_reserve_bounded_deque(owed, max_queue_len, TransportError::QueueFull)?;
                }
            }
        }
    }
    Ok(())
}

fn enqueue_matching_queues(
    listeners: &mut [ListenerSlot],
    local: &LocalAuthority,
    msg: UMessage,
    deadline: Option<MessageDeadline>,
    queue_matches: usize,
    keep_for_push: bool,
) -> Option<UMessage> {
    if queue_matches == 0 {
        return keep_for_push.then_some(msg);
    }
    let mut remaining = queue_matches;
    let mut msg = Some(msg);
    for slot in listeners.iter_mut() {
        let Some(ref current) = msg else {
            break;
        };
        if let ListenerSink::Queue {
            queue,
            receiver_alive,
        } = &mut slot.sink
            && *receiver_alive
            && slot.filter.accepts(local, current.attributes())
        {
            remaining = remaining.saturating_sub(1);
            let delivered = if remaining == 0 && !keep_for_push {
                match msg.take() {
                    Some(m) => m,
                    None => break,
                }
            } else {
                current.clone()
            };
            queue.push_back(QueuedMessage {
                message: delivered,
                deadline,
                delivery: None,
            });
        }
    }
    if keep_for_push { msg } else { None }
}

fn enqueue_matching_pushes(
    listeners: &mut [ListenerSlot],
    local: &LocalAuthority,
    msg: UMessage,
    deadline: Option<MessageDeadline>,
    push_matches: usize,
    tracker: Option<&Arc<DeliveryTracker>>,
) {
    if push_matches == 0 {
        return;
    }
    let mut remaining = push_matches;
    let mut msg = Some(msg);
    for slot in listeners.iter_mut() {
        let Some(ref current) = msg else {
            break;
        };
        if let ListenerSink::Push { draining, owed, .. } = &mut slot.sink
            && !*draining
            && slot.filter.accepts(local, current.attributes())
        {
            remaining = remaining.saturating_sub(1);
            let delivered = if remaining == 0 {
                match msg.take() {
                    Some(m) => m,
                    None => break,
                }
            } else {
                current.clone()
            };
            owed.push_back(QueuedMessage {
                message: delivered,
                deadline,
                delivery: tracker.map(DeliveryTracker::issue_handle),
            });
        }
    }
}

/// Serializes push callback execution for one registration generation and wakes any waiting
/// `unregister()` callers once the active callback completes or unwinds.
struct PushRunningGuard {
    core: Arc<Core>,
    id: ListenerId,
    invocation_id: u64,
    armed: bool,
}

type ClaimedItem = (Arc<PushRegistration>, UMessage, Option<DeliveryHandle>);

fn pop_next_live_owed(
    core: &Core,
    state: &mut State,
    pos: usize,
    dropped: &mut Vec<(QueuedMessage, Option<TransportError>)>,
) -> Option<QueuedMessage> {
    let mut sampled: Option<Result<ClockSample, TransportError>> = None;
    loop {
        let front = {
            let Some(ListenerSlot {
                sink: ListenerSink::Push { owed, .. },
                ..
            }) = state.listeners.get_mut(pos)
            else {
                return None;
            };
            owed.pop_front()?
        };

        let Some(deadline) = front.deadline else {
            return Some(front);
        };

        let need_wall = deadline.wall_ms.is_some();
        let needs_resample = match sampled {
            None => true,
            Some(Ok(sample)) => need_wall && sample.wall_ms.is_none(),
            Some(Err(_)) => false,
        };
        if needs_resample {
            sampled = Some(core.sample_clocks_locked(state, need_wall));
        }

        match sampled {
            Some(Ok(sample)) if !deadline.is_expired(sample) => return Some(front),
            Some(Ok(_)) => dropped.push((front, None)),
            Some(Err(err)) => dropped.push((front, Some(err))),
            None => dropped.push((front, Some(TransportError::ClockUnavailable))),
        }
    }
}

fn release_discarded(dropped: Vec<(QueuedMessage, Option<TransportError>)>) {
    for (msg, err) in dropped {
        if let (Some(handle), Some(err)) = (&msg.delivery, err) {
            handle.record_error(err);
        }
        drop(msg);
    }
}

impl PushRunningGuard {
    fn advance_or_release(&mut self) -> Option<ClaimedItem> {
        if !self.armed {
            return None;
        }
        let (next_item, dropped, wake_list) = {
            let Ok(mut state) = self.core.state.lock() else {
                self.armed = false;
                return None;
            };
            let Some(pos) = state.listeners.iter().position(|slot| slot.id == self.id) else {
                self.armed = false;
                return None;
            };

            let is_draining = matches!(
                state.listeners.get(pos),
                Some(ListenerSlot {
                    sink: ListenerSink::Push { draining: true, .. },
                    ..
                })
            );
            if is_draining {
                let mut dropped = Vec::new();
                let mut wake_list = Vec::new();
                if let Some(ListenerSlot {
                    sink:
                        ListenerSink::Push {
                            owed,
                            running_invocation,
                            unregister_wakers,
                            ..
                        },
                    ..
                }) = state.listeners.get_mut(pos)
                {
                    dropped.extend(owed.drain(..).map(|m| (m, None)));
                    *running_invocation = None;
                    wake_list = std::mem::take(unregister_wakers);
                }
                self.armed = false;
                (None, dropped, wake_list)
            } else {
                let mut dropped = Vec::new();
                let next_msg = pop_next_live_owed(&self.core, &mut state, pos, &mut dropped);

                if let Some(queued) = next_msg {
                    let next_inv = state.alloc_invocation_id();
                    let reg = if let Some(ListenerSlot {
                        sink:
                            ListenerSink::Push {
                                registration,
                                running_invocation,
                                ..
                            },
                        ..
                    }) = state.listeners.get_mut(pos)
                    {
                        *running_invocation = Some(next_inv);
                        self.invocation_id = next_inv;
                        Some(Arc::clone(registration))
                    } else {
                        None
                    };
                    match reg {
                        Some(r) => (
                            Some((r, queued.message, queued.delivery)),
                            dropped,
                            Vec::new(),
                        ),
                        None => {
                            self.armed = false;
                            (None, dropped, Vec::new())
                        }
                    }
                } else {
                    let mut wake_list = Vec::new();
                    if let Some(ListenerSlot {
                        sink:
                            ListenerSink::Push {
                                running_invocation,
                                unregister_wakers,
                                ..
                            },
                        ..
                    }) = state.listeners.get_mut(pos)
                    {
                        *running_invocation = None;
                        wake_list = std::mem::take(unregister_wakers);
                    }
                    self.armed = false;
                    (None, dropped, wake_list)
                }
            }
        };

        release_discarded(dropped);
        for (_, waker) in wake_list {
            waker.wake();
        }
        next_item
    }
}

impl Drop for PushRunningGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let wake_list = if let Ok(mut state) = self.core.state.lock() {
            if let Some(slot) = state.listeners.iter_mut().find(|slot| slot.id == self.id)
                && let ListenerSink::Push {
                    running_invocation,
                    unregister_wakers,
                    ..
                } = &mut slot.sink
            {
                *running_invocation = None;
                std::mem::take(unregister_wakers)
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        for (_, waker) in wake_list {
            waker.wake();
        }
    }
}

fn claim_push_registration(
    core: &Arc<Core>,
    id: ListenerId,
) -> Option<(PushRunningGuard, ClaimedItem)> {
    let (claimed, dropped) = {
        let mut state = core.state.lock().ok()?;
        let pos = state.listeners.iter().position(|slot| slot.id == id)?;
        let can_claim = matches!(
            state.listeners.get(pos),
            Some(ListenerSlot {
                sink: ListenerSink::Push {
                    draining: false,
                    running_invocation: None,
                    ..
                },
                ..
            })
        );
        if !can_claim {
            return None;
        }

        let mut dropped = Vec::new();
        let next_msg = pop_next_live_owed(core, &mut state, pos, &mut dropped);

        let claimed = if let Some(queued) = next_msg {
            let inv_id = state.alloc_invocation_id();
            if let Some(ListenerSlot {
                sink:
                    ListenerSink::Push {
                        registration,
                        running_invocation,
                        ..
                    },
                ..
            }) = state.listeners.get_mut(pos)
            {
                *running_invocation = Some(inv_id);
                Some((
                    PushRunningGuard {
                        core: Arc::clone(core),
                        id,
                        invocation_id: inv_id,
                        armed: true,
                    },
                    (Arc::clone(registration), queued.message, queued.delivery),
                ))
            } else {
                None
            }
        } else {
            None
        };
        (claimed, dropped)
    };
    release_discarded(dropped);
    claimed
}

struct ScopedFuture<'a> {
    transport_id: TransportId,
    listener_id: ListenerId,
    invocation_id: u64,
    inner: BoxFuture<'a, ()>,
}

impl Future for ScopedFuture<'_> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let _scope =
            ActiveCallbackScope::enter(self.transport_id, self.listener_id, self.invocation_id);
        self.inner.as_mut().poll(cx)
    }
}

async fn drive_async_push(
    core: Arc<Core>,
    mut guard: PushRunningGuard,
    mut reg: Arc<PushRegistration>,
    mut msg: UMessage,
    mut delivery: Option<DeliveryHandle>,
) {
    loop {
        {
            let fut = {
                let _scope = ActiveCallbackScope::enter(core.id, guard.id, guard.invocation_id);
                reg.listener.on_receive(msg)
            };
            ScopedFuture {
                transport_id: core.id,
                listener_id: guard.id,
                invocation_id: guard.invocation_id,
                inner: fut,
            }
            .await;
        }
        drop(delivery);

        loop {
            let Some((next_reg, next_msg, next_delivery)) = guard.advance_or_release() else {
                return;
            };
            let sync_result = {
                let _scope = ActiveCallbackScope::enter(core.id, guard.id, guard.invocation_id);
                next_reg.listener.try_on_receive(next_msg)
            };
            match sync_result {
                Ok(()) => {
                    drop(next_delivery);
                }
                Err(returned) => {
                    reg = next_reg;
                    msg = returned;
                    delivery = next_delivery;
                    break;
                }
            }
        }
    }
}

fn drive_claimed_push(
    core: Arc<Core>,
    mut guard: PushRunningGuard,
    mut reg: Arc<PushRegistration>,
    mut msg: UMessage,
    mut delivery: Option<DeliveryHandle>,
) {
    loop {
        let sync_result = {
            let _scope = ActiveCallbackScope::enter(core.id, guard.id, guard.invocation_id);
            reg.listener.try_on_receive(msg)
        };
        match sync_result {
            Ok(()) => {
                drop(delivery);
                if let Some((next_reg, next_msg, next_delivery)) = guard.advance_or_release() {
                    reg = next_reg;
                    msg = next_msg;
                    delivery = next_delivery;
                } else {
                    return;
                }
            }
            Err(returned) => {
                let Some(driver_inner) = core.ensure_driver_inner() else {
                    return;
                };
                let listener_id = guard.id;
                let wake_state = Arc::new(TaskWakeState {
                    woken: AtomicBool::new(false),
                    driver: driver_inner,
                });
                let mut fut: BoxFuture<'static, ()> = Box::pin(drive_async_push(
                    Arc::clone(&core),
                    guard,
                    reg,
                    returned,
                    delivery,
                ));
                let waker = Waker::from(Arc::clone(&wake_state));
                let mut cx = Context::from_waker(&waker);
                if fut.as_mut().poll(&mut cx).is_pending() {
                    core.spawn_driver_task(DriverTask {
                        core: Arc::clone(&core),
                        listener_id,
                        fut,
                        wake_state,
                    });
                }
                return;
            }
        }
    }
}

fn pump_push_registrations(core: &Arc<Core>, push_ids: &[ListenerId]) {
    for &id in push_ids {
        if let Some((guard, (reg, msg, delivery))) = claim_push_registration(core, id) {
            drive_claimed_push(Arc::clone(core), guard, reg, msg, delivery);
        }
    }
}

fn poll_listener_locked(
    state: &mut State,
    listener_id: ListenerId,
    now: ClockSample,
) -> Result<Option<UMessage>, TransportError> {
    let Some(slot) = state.listeners.iter_mut().find(|l| l.id == listener_id) else {
        return Err(TransportError::ListenerClosed);
    };
    let ListenerSink::Queue { queue, .. } = &mut slot.sink else {
        return Err(TransportError::ListenerClosed);
    };
    while let Some(front) = queue.front() {
        if front.is_expired(now) {
            queue.pop_front();
        } else {
            return Ok(queue.pop_front().map(|q| q.message));
        }
    }
    Ok(None)
}

fn poll_waiter_state(
    state: &mut State,
    waiter_id: u64,
    request_deadline: MessageDeadline,
    now: ClockSample,
    completed: &mut bool,
) -> Result<Option<UMessage>, TransportError> {
    // Check request TTL freshness BEFORE dequeuing any response, matching only this waiter's
    // monotonic `waiter_id` so an expired waiter can never clobber a newer waiter reusing the UUID.
    if request_deadline.is_expired(now) {
        remove_waiter(state, waiter_id);
        *completed = true;
        return Err(TransportError::Expired);
    }
    let Some(idx) = state.waiters.iter().position(|w| w.waiter_id == waiter_id) else {
        *completed = true;
        return Err(TransportError::AlreadyCompleted);
    };
    let response_expired = state
        .waiters
        .get(idx)
        .and_then(|w| w.response.as_ref().map(|q| q.is_expired(now)));
    match response_expired {
        Some(true) => {
            state.waiters.swap_remove(idx);
            *completed = true;
            Err(TransportError::Expired)
        }
        Some(false) => {
            let slot = state.waiters.swap_remove(idx);
            *completed = true;
            Ok(slot.response.map(|q| q.message))
        }
        None => Ok(None),
    }
}

fn remove_listener(state: &mut State, id: ListenerId) -> Option<ListenerSlot> {
    state
        .listeners
        .iter()
        .position(|slot| slot.id == id)
        .map(|idx| state.listeners.swap_remove(idx))
}

fn remove_waiter(state: &mut State, waiter_id: u64) -> bool {
    if let Some(idx) = state.waiters.iter().position(|w| w.waiter_id == waiter_id) {
        state.waiters.swap_remove(idx);
        true
    } else {
        false
    }
}

fn try_reserve_bounded_vec<T>(
    vec: &mut Vec<T>,
    max_cap: usize,
    err: TransportError,
) -> Result<(), TransportError> {
    if vec.len() == vec.capacity() {
        let add = vec.capacity().max(1).min(max_cap.saturating_sub(vec.len()));
        if add > 0 {
            vec.try_reserve_exact(add).map_err(|_| err)?;
        }
    }
    Ok(())
}

fn try_reserve_bounded_deque<T>(
    deque: &mut VecDeque<T>,
    max_cap: usize,
    err: TransportError,
) -> Result<(), TransportError> {
    if deque.len() == deque.capacity() {
        let add = deque
            .capacity()
            .max(1)
            .min(max_cap.saturating_sub(deque.len()));
        if add > 0 {
            deque.try_reserve_exact(add).map_err(|_| err)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
