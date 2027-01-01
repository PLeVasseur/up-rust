// SPDX-License-Identifier: Apache-2.0
#![forbid(unsafe_code)]

//! Clean-room bounded in-memory uProtocol loopback transport (`std` only, zero external crates
//! beyond workspace `up-core` and `up-rust`).
//!
//! > `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! > `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`
//!
//! All transport state lives in a single `Arc<Shared>` holding one `Mutex<State>` and two
//! `Condvar`s (`listener_cv`, `rpc_cv`). [`InMemoryTransport`] implements [`up_rust::UTransport`]
//! and [`up_rust::TransportIdentity`] alongside its bounded synchronous loopback methods
//! (`register_listener`, `publish`, `send_notification`, `send_request`, `send_response`, `call`).
//! Listener registration validates filters and checks duplicates and capacity bounds before any
//! allocation, RAII [`ListenerGuard`] drop and [`ListenerGuard::revoke`] wake parked
//! [`ListenerReceiver`] threads promptly, single-response RPC correlation assigns monotonic waiter
//! IDs, resolves endpoints against [`LocalAuthority`], checks TTL freshness before dequeue on both
//! waiter and listener paths against an injectable [`MonotonicClock`] (defaulting to
//! [`StdMonotonicClock`]), refuses unreliable or regressing clock samples fail-closed with
//! [`TransportError::ClockUnavailable`], and refuses poisoned mutexes fail-closed without recovery.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

pub use up_core::{EncodingId, UCode, UMessageType, UUID, UUri};
pub use up_rust::platform::{MonotonicClock, StdMonotonicClock};
use up_rust::transport::spi::{self, ListenerHandle};
use up_rust::{
    BoxFuture, CommitError, ListenerId, SendFuture, TransportId, TransportIdentity, UListener,
    UTransport,
};
pub use up_rust::{
    LocalAuthority, MessageFilter, MessageFilterError, UAttributes, UMessage, UStatus,
};

/// Upper bound on any single `Condvar::wait_timeout` slice so OS `timespec` arithmetic never
/// overflows on 32-bit or 64-bit targets even when a caller supplies `Duration::MAX`.
const MAX_CV_WAIT_SLICE: Duration = Duration::from_secs(3_600);

type PushBatch = (Vec<Arc<dyn UListener>>, Option<UMessage>);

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
    /// The monotonic clock returned no sample or moved backwards.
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
            Self::ClockUnavailable => {
                f.write_str("monotonic clock sample unavailable or regressed")
            }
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

#[derive(Debug)]
struct QueuedMessage {
    message: UMessage,
    deadline_ms: Option<u64>,
}

impl QueuedMessage {
    fn is_expired(&self, now_ms: u64) -> bool {
        self.deadline_ms.is_some_and(|deadline| now_ms >= deadline)
    }
}

enum ListenerSink {
    Queue {
        queue: VecDeque<QueuedMessage>,
        receiver_alive: bool,
    },
    Push {
        listener: Arc<dyn UListener>,
        refs: usize,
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
            Self::Push { refs, .. } => f.debug_struct("Push").field("refs", refs).finish(),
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
    deadline_ms: u64,
    response: Option<QueuedMessage>,
}

#[derive(Debug, Default)]
struct State {
    next_waiter_id: u64,
    last_tick_ms: Option<u64>,
    parked_receivers: usize,
    parked_waiters: usize,
    listeners: Vec<ListenerSlot>,
    waiters: Vec<RpcWaiterSlot>,
    pull_queue: VecDeque<QueuedMessage>,
}

#[derive(Debug)]
struct Shared {
    id: TransportId,
    config: TransportConfig,
    local_authority: LocalAuthority,
    clock: TransportClock,
    state: Mutex<State>,
    listener_cv: Condvar,
    rpc_cv: Condvar,
}

impl Shared {
    fn lock_state(&self) -> Result<MutexGuard<'_, State>, TransportError> {
        self.state.lock().map_err(|_| TransportError::Poisoned)
    }

    fn sample_clock_locked(&self, state: &mut State) -> Result<u64, TransportError> {
        let tick = self
            .clock
            .tick_ms()
            .ok_or(TransportError::ClockUnavailable)?;
        if let Some(prev) = state.last_tick_ms
            && tick < prev
        {
            return Err(TransportError::ClockUnavailable);
        }
        state.last_tick_ms = Some(tick);
        Ok(tick)
    }
}

impl ListenerHandle for Shared {
    fn revoke(&self, id: ListenerId) -> Result<(), UStatus> {
        let mut state = self.lock_state().map_err(UStatus::from)?;
        let Some(pos) = state
            .listeners
            .iter()
            .position(|slot| slot.id == id && matches!(slot.sink, ListenerSink::Push { .. }))
        else {
            return Err(UStatus::from_code(UCode::NotFound));
        };
        if let Some(slot) = state.listeners.get_mut(pos)
            && let ListenerSink::Push { refs, .. } = &mut slot.sink
        {
            *refs = refs.saturating_sub(1);
            if *refs == 0 {
                state.listeners.swap_remove(pos);
            }
        }
        Ok(())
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
    /// and empty tables (allocates only the shared state header).
    pub fn new(config: TransportConfig) -> Self {
        Self::with_local_authority(config, LocalAuthority::unnamed())
    }

    /// Creates a new transport bound to a validated [`LocalAuthority`], the default
    /// [`StdMonotonicClock`], and empty tables.
    pub fn with_local_authority(config: TransportConfig, local_authority: LocalAuthority) -> Self {
        Self::from_parts(
            config,
            local_authority,
            TransportClock::System(StdMonotonicClock::new()),
        )
    }

    /// Creates a new transport with an unnamed local authority and an injected [`MonotonicClock`].
    ///
    /// Every TTL, expiry, and wait deadline reads from `clock`. When driving a manual or virtual
    /// clock alongside blocked receivers or RPC waiters, call [`Self::sweep_expired`] after
    /// advancing `clock` so parked callers re-check deadlines immediately.
    pub fn with_clock(config: TransportConfig, clock: Arc<dyn MonotonicClock>) -> Self {
        Self::with_local_authority_and_clock(config, LocalAuthority::unnamed(), clock)
    }

    /// Creates a new transport bound to a validated [`LocalAuthority`] and an injected
    /// [`MonotonicClock`].
    pub fn with_local_authority_and_clock(
        config: TransportConfig,
        local_authority: LocalAuthority,
        clock: Arc<dyn MonotonicClock>,
    ) -> Self {
        Self::from_parts(config, local_authority, TransportClock::Custom(clock))
    }

    fn from_parts(
        config: TransportConfig,
        local_authority: LocalAuthority,
        clock: TransportClock,
    ) -> Self {
        let id = TransportId::try_issue().unwrap_or(TransportId(0));
        Self {
            shared: Arc::new(Shared {
                id,
                config,
                local_authority,
                clock,
                state: Mutex::new(State::default()),
                listener_cv: Condvar::new(),
                rpc_cv: Condvar::new(),
            }),
        }
    }

    /// Returns the configured bounds.
    pub fn config(&self) -> TransportConfig {
        self.shared.config
    }

    /// Borrows the transport's validated local device authority.
    #[must_use]
    pub fn local_authority(&self) -> &LocalAuthority {
        &self.shared.local_authority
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
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn pending_rpc_count(&self) -> Result<usize, TransportError> {
        let mut state = self.shared.lock_state()?;
        let now = self.shared.sample_clock_locked(&mut state)?;
        let before = state.waiters.len();
        state.waiters.retain(|w| now < w.deadline_ms);
        if state.waiters.len() < before {
            self.shared.rpc_cv.notify_all();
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
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn sweep_expired(&self) -> Result<usize, TransportError> {
        let mut state = self.shared.lock_state()?;
        let now = self.shared.sample_clock_locked(&mut state)?;
        let mut evicted = 0usize;

        let waiters_before = state.waiters.len();
        state.waiters.retain(|w| now < w.deadline_ms);
        evicted = evicted.saturating_add(waiters_before.saturating_sub(state.waiters.len()));

        for slot in &mut state.listeners {
            if let ListenerSink::Queue { queue, .. } = &mut slot.sink {
                let before = queue.len();
                queue.retain(|q| !q.is_expired(now));
                evicted = evicted.saturating_add(before.saturating_sub(queue.len()));
            }
        }

        let pull_before = state.pull_queue.len();
        state.pull_queue.retain(|q| !q.is_expired(now));
        evicted = evicted.saturating_add(pull_before.saturating_sub(state.pull_queue.len()));

        self.shared.listener_cv.notify_all();
        self.shared.rpc_cv.notify_all();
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
                    .resolved_eq(&filter, &self.shared.local_authority)
        }) {
            return Err(TransportError::DuplicateListener);
        }
        if state.listeners.len() >= self.shared.config.max_listeners {
            return Err(TransportError::ListenerCapacityExceeded);
        }
        let id = ListenerId::try_issue().map_err(|_| TransportError::ListenerCapacityExceeded)?;

        try_reserve_bounded_vec(
            &mut state.listeners,
            self.shared.config.max_listeners,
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
    /// Delivers to matching synchronous [`ListenerReceiver`] queues and any matching [`UListener`]
    /// registered through [`UTransport::register_listener`] that accepts [`UListener::try_on_receive`].
    ///
    /// # Errors
    ///
    /// * [`TransportError::PayloadTooLarge`] if payload exceeds [`TransportConfig::max_payload_bytes`].
    /// * [`TransportError::InvalidMessage`] if `msg` is not a valid `Publish` message or has an
    ///   unrepresentable TTL deadline.
    /// * [`TransportError::QueueFull`] if any matching listener queue is full (atomic: no partial
    ///   fan-out occurs).
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn publish(&self, msg: UMessage) -> Result<usize, TransportError> {
        self.deliver_uncorrelated(msg, UMessageType::Publish, false)
    }

    /// Sends a `Notification` message to all matching active listeners.
    ///
    /// Delivers to matching synchronous [`ListenerReceiver`] queues and any matching [`UListener`]
    /// registered through [`UTransport::register_listener`] that accepts [`UListener::try_on_receive`].
    ///
    /// # Errors
    ///
    /// * [`TransportError::PayloadTooLarge`] if payload exceeds [`TransportConfig::max_payload_bytes`].
    /// * [`TransportError::InvalidMessage`] if `msg` is not a valid `Notification` message.
    /// * [`TransportError::QueueFull`] if any matching listener queue is full (atomic).
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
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
    /// * [`TransportError::DuplicateRequestId`] if an unexpired waiter already holds `msg.id()`.
    /// * [`TransportError::RpcCapacityExceeded`] if [`TransportConfig::max_pending_rpcs`] is reached.
    /// * [`TransportError::NoMatchingListener`] if no active listener matches the request.
    /// * [`TransportError::QueueFull`] if a matching listener queue is full.
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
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

        let (push_targets, msg_for_push, waiter_id, deadline_ms) = {
            let mut state = self.shared.lock_state()?;
            let now = self.shared.sample_clock_locked(&mut state)?;
            let deadline_ms = now
                .checked_add(u64::from(ttl_ms))
                .ok_or(TransportError::InvalidMessage("TTL overflow"))?;

            let before = state.waiters.len();
            state.waiters.retain(|w| now < w.deadline_ms);
            if state.waiters.len() < before {
                self.shared.rpc_cv.notify_all();
            }

            if state.waiters.iter().any(|w| w.request_id == request_id) {
                return Err(TransportError::DuplicateRequestId);
            }
            if state.waiters.len() >= self.shared.config.max_pending_rpcs {
                return Err(TransportError::RpcCapacityExceeded);
            }

            let max_q = self.shared.config.max_queue_len;
            let (queue_matches, push_matches) = check_matching_listeners(
                &mut state.listeners,
                &self.shared.local_authority,
                attrs,
                now,
                max_q,
            )?;
            if queue_matches == 0 && push_matches == 0 {
                return Err(TransportError::NoMatchingListener);
            }

            let waiter_id = state
                .next_waiter_id
                .checked_add(1)
                .ok_or(TransportError::RpcCapacityExceeded)?;
            try_reserve_bounded_vec(
                &mut state.waiters,
                self.shared.config.max_pending_rpcs,
                TransportError::RpcCapacityExceeded,
            )?;
            let push_targets = collect_push_targets(
                &state.listeners,
                &self.shared.local_authority,
                attrs,
                push_matches,
            )?;
            reserve_matching_queues(
                &mut state.listeners,
                &self.shared.local_authority,
                attrs,
                max_q,
            )?;

            state.next_waiter_id = waiter_id;
            state.waiters.push(RpcWaiterSlot {
                waiter_id,
                request_id,
                expected_responder,
                expected_caller,
                deadline_ms,
                response: None,
            });

            let remaining_msg = enqueue_matching_queues(
                &mut state.listeners,
                &self.shared.local_authority,
                msg,
                Some(deadline_ms),
                queue_matches,
                !push_targets.is_empty(),
            );
            if queue_matches > 0 {
                self.shared.listener_cv.notify_all();
            }
            (push_targets, remaining_msg, waiter_id, deadline_ms)
        };

        deliver_push_sync(push_targets, msg_for_push);

        Ok(RpcWaiter {
            shared: Arc::clone(&self.shared),
            waiter_id,
            request_id,
            deadline_ms,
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
    /// * [`TransportError::Expired`] if the correlated request TTL has already elapsed.
    /// * [`TransportError::CorrelationMismatch`] if response endpoints do not match the request.
    /// * [`TransportError::DuplicateResponse`] if a response was already correlated for `reqid`.
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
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
        let now = self.shared.sample_clock_locked(&mut state)?;
        let own_deadline = compute_optional_deadline(now, attrs.ttl())?;

        let Some(idx) = state.waiters.iter().position(|w| w.request_id == reqid) else {
            return Err(TransportError::NoMatchingRequest);
        };

        let is_expired = state.waiters.get(idx).is_some_and(|w| now >= w.deadline_ms);
        if is_expired {
            state.waiters.swap_remove(idx);
            self.shared.rpc_cv.notify_all();
            return Err(TransportError::Expired);
        }

        let Some(waiter) = state.waiters.get_mut(idx) else {
            return Err(TransportError::NoMatchingRequest);
        };
        if !uri_resolved_eq(
            attrs.source(),
            &waiter.expected_responder,
            &self.shared.local_authority,
        ) || !uri_resolved_eq(sink, &waiter.expected_caller, &self.shared.local_authority)
        {
            return Err(TransportError::CorrelationMismatch);
        }
        if waiter.response.is_some() {
            return Err(TransportError::DuplicateResponse);
        }

        let effective_deadline = own_deadline.map_or(waiter.deadline_ms, |resp_dl| {
            resp_dl.min(waiter.deadline_ms)
        });
        waiter.response = Some(QueuedMessage {
            message: msg,
            deadline_ms: Some(effective_deadline),
        });
        self.shared.rpc_cv.notify_all();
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
        let max = self.shared.config.max_payload_bytes;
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
        let (queue_matches, push_targets, msg_for_push) = {
            let mut state = self.shared.lock_state()?;
            let now = self.shared.sample_clock_locked(&mut state)?;
            let deadline_ms = compute_optional_deadline(now, attrs.ttl())?;
            let max_q = self.shared.config.max_queue_len;
            let (queue_matches, push_matches) = check_matching_listeners(
                &mut state.listeners,
                &self.shared.local_authority,
                attrs,
                now,
                max_q,
            )?;
            if queue_matches == 0 && push_matches == 0 {
                return Ok(0);
            }
            let push_targets = collect_push_targets(
                &state.listeners,
                &self.shared.local_authority,
                attrs,
                push_matches,
            )?;
            reserve_matching_queues(
                &mut state.listeners,
                &self.shared.local_authority,
                attrs,
                max_q,
            )?;
            let remaining_msg = enqueue_matching_queues(
                &mut state.listeners,
                &self.shared.local_authority,
                msg,
                deadline_ms,
                queue_matches,
                !push_targets.is_empty(),
            );
            if queue_matches > 0 {
                self.shared.listener_cv.notify_all();
            }
            (queue_matches, push_targets, remaining_msg)
        };
        let push_delivered = deliver_push_sync(push_targets, msg_for_push);
        Ok(queue_matches.saturating_add(push_delivered))
    }

    fn admit_classic_send(
        &self,
        msg: UMessage,
        observed: &AtomicBool,
    ) -> Result<PushBatch, TransportError> {
        self.validate_payload(&msg)?;
        let attrs = msg.attributes();
        let has_payload = msg
            .try_payload()
            .map_err(|_| TransportError::InvalidMessage("payload owner extent mismatch"))?
            .is_some();
        if attrs.validate(has_payload).is_err() {
            return Err(TransportError::InvalidMessage("invalid message attributes"));
        }

        let mut state = self.shared.lock_state()?;
        let now = self.shared.sample_clock_locked(&mut state)?;
        let deadline_ms = compute_optional_deadline(now, attrs.ttl())?;
        let max_q = self.shared.config.max_queue_len;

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
                let is_expired = state.waiters.get(idx).is_some_and(|w| now >= w.deadline_ms);
                if is_expired {
                    state.waiters.swap_remove(idx);
                    self.shared.rpc_cv.notify_all();
                    return Err(TransportError::Expired);
                }
                if let Some(waiter) = state.waiters.get(idx) {
                    if !uri_resolved_eq(
                        attrs.source(),
                        &waiter.expected_responder,
                        &self.shared.local_authority,
                    ) || !uri_resolved_eq(
                        sink,
                        &waiter.expected_caller,
                        &self.shared.local_authority,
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

        let (queue_matches, push_matches) = check_matching_listeners(
            &mut state.listeners,
            &self.shared.local_authority,
            attrs,
            now,
            max_q,
        )?;

        if queue_matches == 0 && push_matches == 0 && matched_waiter_idx.is_none() {
            state.pull_queue.retain(|q| !q.is_expired(now));
            if state.pull_queue.len() >= max_q {
                return Err(TransportError::QueueFull);
            }
            try_reserve_bounded_deque(&mut state.pull_queue, max_q, TransportError::QueueFull)?;
            observed.store(true, Ordering::Release);
            state.pull_queue.push_back(QueuedMessage {
                message: msg,
                deadline_ms,
            });
            return Ok((Vec::new(), None));
        }

        let push_targets = collect_push_targets(
            &state.listeners,
            &self.shared.local_authority,
            attrs,
            push_matches,
        )?;
        reserve_matching_queues(
            &mut state.listeners,
            &self.shared.local_authority,
            attrs,
            max_q,
        )?;

        // Linearization point: every allocation and capacity check succeeded.
        observed.store(true, Ordering::Release);

        let mut msg_opt = Some(msg);
        if let Some(idx) = matched_waiter_idx
            && let Some(waiter) = state.waiters.get_mut(idx)
        {
            let needs_more = queue_matches > 0 || !push_targets.is_empty();
            let for_waiter = if needs_more {
                msg_opt.clone()
            } else {
                msg_opt.take()
            };
            if let Some(waiter_msg) = for_waiter {
                let effective_deadline = deadline_ms.map_or(waiter.deadline_ms, |resp_dl| {
                    resp_dl.min(waiter.deadline_ms)
                });
                waiter.response = Some(QueuedMessage {
                    message: waiter_msg,
                    deadline_ms: Some(effective_deadline),
                });
                self.shared.rpc_cv.notify_all();
            }
        }

        let msg_for_push = if let Some(m) = msg_opt {
            enqueue_matching_queues(
                &mut state.listeners,
                &self.shared.local_authority,
                m,
                deadline_ms,
                queue_matches,
                !push_targets.is_empty(),
            )
        } else {
            None
        };
        if queue_matches > 0 {
            self.shared.listener_cv.notify_all();
        }
        Ok((push_targets, msg_for_push))
    }

    fn send_classic<'a>(
        transport: impl Deref<Target = Self> + Send + 'a,
        message: UMessage,
    ) -> SendFuture<'a> {
        let exposed = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&exposed);
        SendFuture::new(
            Box::pin(async move {
                let (push_targets, msg_for_push) = transport
                    .admit_classic_send(message, &observed)
                    .map_err(|err| CommitError::not_exposed(UStatus::from(err)))?;
                deliver_push_async(push_targets, msg_for_push).await;
                Ok(())
            }),
            exposed,
        )
    }
}

impl TransportIdentity for InMemoryTransport {
    fn transport_id(&self) -> TransportId {
        self.shared.id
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
            let mut state = self.shared.lock_state().map_err(UStatus::from)?;
            let now = self
                .shared
                .sample_clock_locked(&mut state)
                .map_err(UStatus::from)?;
            state.pull_queue.retain(|q| !q.is_expired(now));
            let pos = state
                .pull_queue
                .iter()
                .position(|q| filter.accepts(&self.shared.local_authority, q.message.attributes()));
            match pos.and_then(|idx| state.pull_queue.remove(idx)) {
                Some(queued) => Ok(queued.message),
                None => Err(UStatus::fail(UCode::NotFound, "no matching message queued")),
            }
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
                    .resolved_eq(&filter, &self.shared.local_authority)
                    && matches!(
                        &slot.sink,
                        ListenerSink::Push { listener: cur, .. } if Arc::ptr_eq(cur, &listener)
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
            if state.listeners.len() >= self.shared.config.max_listeners {
                return Err(TransportError::ListenerCapacityExceeded.into());
            }
            let id = ListenerId::try_issue()?;
            try_reserve_bounded_vec(
                &mut state.listeners,
                self.shared.config.max_listeners,
                TransportError::ListenerCapacityExceeded,
            )
            .map_err(UStatus::from)?;
            state.listeners.push(ListenerSlot {
                id,
                filter,
                sink: ListenerSink::Push { listener, refs: 1 },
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
        let mut state = self.shared.lock_state()?;
        self.active = false;
        remove_listener(&mut state, self.id);
        self.shared.listener_cv.notify_all();
        Ok(())
    }
}

impl Drop for ListenerGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Ok(mut state) = self.shared.state.lock() {
            remove_listener(&mut state, self.id);
            self.shared.listener_cv.notify_all();
        }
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
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn try_recv(&self) -> Result<Option<UMessage>, TransportError> {
        let mut state = self.shared.lock_state()?;
        let now = self.shared.sample_clock_locked(&mut state)?;
        poll_listener_locked(&mut state, self.id, now)
    }

    /// Blocks until a fresh message arrives or the paired [`ListenerGuard`] is dropped or revoked.
    ///
    /// # Errors
    ///
    /// * [`TransportError::ListenerClosed`] if the paired [`ListenerGuard`] was dropped or revoked.
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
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
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<UMessage, TransportError> {
        self.recv_with_mode(WaitMode::Timeout(timeout))
    }

    fn recv_with_mode(&self, mode: WaitMode) -> Result<UMessage, TransportError> {
        let mut state = self.shared.lock_state()?;
        let mut now = self.shared.sample_clock_locked(&mut state)?;
        let deadline_ms = match mode {
            WaitMode::Unbounded => None,
            WaitMode::Timeout(timeout) => Some(saturating_deadline_ms(now, timeout)),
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
                        .listener_cv
                        .wait(state)
                        .map_err(|_| TransportError::Poisoned)?;
                    next.parked_receivers = next.parked_receivers.saturating_sub(1);
                    next
                }
                Some(dl) if now >= dl => return Err(TransportError::Timeout),
                Some(dl) => {
                    let remaining = Duration::from_millis(dl.saturating_sub(now));
                    state.parked_receivers = state.parked_receivers.saturating_add(1);
                    let mut next = wait_timeout(&self.shared.listener_cv, state, remaining)?;
                    next.parked_receivers = next.parked_receivers.saturating_sub(1);
                    next
                }
            };
            now = self.shared.sample_clock_locked(&mut state)?;
        }
    }
}

impl Drop for ListenerReceiver {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.state.lock()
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
    deadline_ms: u64,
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
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn try_recv(&mut self) -> Result<Option<UMessage>, TransportError> {
        if self.completed {
            return Err(TransportError::AlreadyCompleted);
        }
        let mut state = self.shared.lock_state()?;
        let now = self.shared.sample_clock_locked(&mut state)?;
        poll_waiter_state(
            &mut state,
            self.waiter_id,
            self.deadline_ms,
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
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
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
    /// * [`TransportError::ClockUnavailable`] if the monotonic clock failed or regressed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<UMessage, TransportError> {
        self.recv_with_timeout(Some(timeout))
    }

    fn recv_with_timeout(&mut self, timeout: Option<Duration>) -> Result<UMessage, TransportError> {
        if self.completed {
            return Err(TransportError::AlreadyCompleted);
        }
        let mut state = self.shared.lock_state()?;
        let mut now = self.shared.sample_clock_locked(&mut state)?;
        let wait_deadline_ms = match timeout {
            Some(duration) => saturating_deadline_ms(now, duration).min(self.deadline_ms),
            None => self.deadline_ms,
        };
        loop {
            if let Some(msg) = poll_waiter_state(
                &mut state,
                self.waiter_id,
                self.deadline_ms,
                now,
                &mut self.completed,
            )? {
                return Ok(msg);
            }
            if now >= wait_deadline_ms {
                return Err(TransportError::Timeout);
            }
            let remaining = Duration::from_millis(wait_deadline_ms.saturating_sub(now));
            state.parked_waiters = state.parked_waiters.saturating_add(1);
            let mut next = wait_timeout(&self.shared.rpc_cv, state, remaining)?;
            next.parked_waiters = next.parked_waiters.saturating_sub(1);
            state = next;
            now = self.shared.sample_clock_locked(&mut state)?;
        }
    }
}

impl Drop for RpcWaiter {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        self.completed = true;
        if let Ok(mut state) = self.shared.state.lock()
            && remove_waiter(&mut state, self.waiter_id)
        {
            self.shared.rpc_cv.notify_all();
        }
    }
}

fn compute_optional_deadline(now_ms: u64, ttl_ms: u32) -> Result<Option<u64>, TransportError> {
    if ttl_ms == 0 {
        return Ok(None);
    }
    now_ms
        .checked_add(u64::from(ttl_ms))
        .map(Some)
        .ok_or(TransportError::InvalidMessage("TTL overflow"))
}

fn check_matching_listeners(
    listeners: &mut [ListenerSlot],
    local: &LocalAuthority,
    attrs: &UAttributes,
    now_ms: u64,
    max_queue_len: usize,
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
                    queue.retain(|q| !q.is_expired(now_ms));
                    if queue.len() >= max_queue_len {
                        return Err(TransportError::QueueFull);
                    }
                    queue_matches = queue_matches
                        .checked_add(1)
                        .ok_or(TransportError::ListenerCapacityExceeded)?;
                }
            }
            ListenerSink::Push { .. } => {
                push_matches = push_matches
                    .checked_add(1)
                    .ok_or(TransportError::ListenerCapacityExceeded)?;
            }
        }
    }
    Ok((queue_matches, push_matches))
}

fn collect_push_targets(
    listeners: &[ListenerSlot],
    local: &LocalAuthority,
    attrs: &UAttributes,
    push_matches: usize,
) -> Result<Vec<Arc<dyn UListener>>, TransportError> {
    if push_matches == 0 {
        return Ok(Vec::new());
    }
    let mut targets = Vec::new();
    targets
        .try_reserve_exact(push_matches)
        .map_err(|_| TransportError::ListenerCapacityExceeded)?;
    for slot in listeners {
        if let ListenerSink::Push { listener, .. } = &slot.sink
            && slot.filter.accepts(local, attrs)
        {
            targets.push(Arc::clone(listener));
        }
    }
    Ok(targets)
}

fn reserve_matching_queues(
    listeners: &mut [ListenerSlot],
    local: &LocalAuthority,
    attrs: &UAttributes,
    max_queue_len: usize,
) -> Result<(), TransportError> {
    for slot in listeners.iter_mut() {
        if let ListenerSink::Queue {
            queue,
            receiver_alive,
        } = &mut slot.sink
            && *receiver_alive
            && slot.filter.accepts(local, attrs)
        {
            try_reserve_bounded_deque(queue, max_queue_len, TransportError::QueueFull)?;
        }
    }
    Ok(())
}

fn enqueue_matching_queues(
    listeners: &mut [ListenerSlot],
    local: &LocalAuthority,
    msg: UMessage,
    deadline_ms: Option<u64>,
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
                deadline_ms,
            });
        }
    }
    if keep_for_push { msg } else { None }
}

fn deliver_push_sync(push_targets: Vec<Arc<dyn UListener>>, mut msg: Option<UMessage>) -> usize {
    let mut delivered = 0usize;
    let mut remaining = push_targets.len();
    for listener in push_targets {
        let Some(ref current) = msg else {
            break;
        };
        remaining = remaining.saturating_sub(1);
        let item = if remaining == 0 {
            match msg.take() {
                Some(m) => m,
                None => break,
            }
        } else {
            current.clone()
        };
        if listener.try_on_receive(item).is_ok() {
            delivered = delivered.saturating_add(1);
        }
    }
    delivered
}

async fn deliver_push_async(push_targets: Vec<Arc<dyn UListener>>, mut msg: Option<UMessage>) {
    let mut remaining = push_targets.len();
    for listener in push_targets {
        let Some(ref current) = msg else {
            break;
        };
        remaining = remaining.saturating_sub(1);
        let item = if remaining == 0 {
            match msg.take() {
                Some(m) => m,
                None => break,
            }
        } else {
            current.clone()
        };
        if let Err(returned) = listener.try_on_receive(item) {
            listener.on_receive(returned).await;
        }
    }
}

fn poll_listener_locked(
    state: &mut State,
    listener_id: ListenerId,
    now_ms: u64,
) -> Result<Option<UMessage>, TransportError> {
    let Some(slot) = state.listeners.iter_mut().find(|l| l.id == listener_id) else {
        return Err(TransportError::ListenerClosed);
    };
    let ListenerSink::Queue { queue, .. } = &mut slot.sink else {
        return Err(TransportError::ListenerClosed);
    };
    while let Some(front) = queue.front() {
        if front.is_expired(now_ms) {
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
    request_deadline_ms: u64,
    now_ms: u64,
    completed: &mut bool,
) -> Result<Option<UMessage>, TransportError> {
    // Check request TTL freshness BEFORE dequeuing any response, matching only this waiter's
    // monotonic `waiter_id` so an expired waiter can never clobber a newer waiter reusing the UUID.
    if now_ms >= request_deadline_ms {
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
        .and_then(|w| w.response.as_ref().map(|q| q.is_expired(now_ms)));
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

fn remove_listener(state: &mut State, id: ListenerId) {
    if let Some(idx) = state.listeners.iter().position(|slot| slot.id == id) {
        state.listeners.swap_remove(idx);
    }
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
