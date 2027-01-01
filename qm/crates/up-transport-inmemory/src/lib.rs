// SPDX-License-Identifier: Apache-2.0
#![forbid(unsafe_code)]

//! Clean-room bounded in-memory uProtocol loopback transport (`std` only, zero external crates
//! beyond workspace `up-core` and `up-rust`).
//!
//! > `PRODUCTION = NO-GO` · `SILICON_QUALIFICATION = NO-GO` · `ASIL-B = NO-GO`
//! > `QEMU_EMULATED_ONLY` · `PRODUCT_QUALIFICATION_PASS = false`
//!
//! All transport state lives in a single `Arc<Shared>` holding one `Mutex<State>` and two
//! `Condvar`s (`listener_cv`, `rpc_cv`). Listener registration validates filters and checks
//! duplicates and capacity bounds before any allocation, RAII [`ListenerGuard`] drop and
//! [`ListenerGuard::revoke`] wake parked [`ListenerReceiver`] threads promptly, single-response
//! RPC correlation verifies endpoints and checks TTL freshness before dequeue on both waiter and
//! listener paths, and every lock acquisition and condvar wait refuses poisoned mutexes fail-closed
//! without recovery.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub use up_core::{EncodingId, UCode, UMessageType, UUID, UUri};
pub use up_rust::{
    LocalAuthority, MessageFilter, MessageFilterError, UAttributes, UMessage, UStatus,
};

#[expect(
    clippy::disallowed_methods,
    reason = "in-memory transport monotonic TTL deadline source"
)]
fn monotonic_now() -> Instant {
    Instant::now()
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
    cv.wait_timeout(guard, timeout)
        .map(|(state, _)| state)
        .map_err(|_| TransportError::Poisoned)
}

/// Resource bounds for [`InMemoryTransport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct TransportConfig {
    /// Maximum simultaneously registered listeners.
    pub max_listeners: usize,
    /// Maximum queued messages per listener receiver.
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
            TransportError::Poisoned => UCode::Internal,
        };
        UStatus::fail(code, error.to_string())
    }
}

#[derive(Debug)]
struct QueuedMessage {
    message: UMessage,
    deadline: Option<Instant>,
}

impl QueuedMessage {
    fn is_expired(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }
}

#[derive(Debug)]
struct ListenerSlot {
    id: u64,
    filter: MessageFilter,
    queue: VecDeque<QueuedMessage>,
    receiver_alive: bool,
}

#[derive(Debug)]
struct RpcWaiterSlot {
    request_id: UUID,
    expected_responder: UUri,
    expected_caller: UUri,
    deadline: Instant,
    response: Option<QueuedMessage>,
}

#[derive(Debug, Default)]
struct State {
    next_listener_id: u64,
    listeners: Vec<ListenerSlot>,
    waiters: Vec<RpcWaiterSlot>,
}

#[derive(Debug)]
struct Shared {
    config: TransportConfig,
    local_authority: LocalAuthority,
    state: Mutex<State>,
    listener_cv: Condvar,
    rpc_cv: Condvar,
}

impl Shared {
    fn lock_state(&self) -> Result<MutexGuard<'_, State>, TransportError> {
        self.state.lock().map_err(|_| TransportError::Poisoned)
    }
}

/// Bounded in-memory uProtocol loopback transport with on-demand allocation.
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
    /// Creates a new transport with an unnamed local authority and empty tables
    /// (allocates only the shared state header).
    pub fn new(config: TransportConfig) -> Self {
        Self::with_local_authority(config, LocalAuthority::unnamed())
    }

    /// Creates a new transport bound to a validated [`LocalAuthority`] and empty tables.
    pub fn with_local_authority(config: TransportConfig, local_authority: LocalAuthority) -> Self {
        Self {
            shared: Arc::new(Shared {
                config,
                local_authority,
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

    /// Returns the current number of active listeners.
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
    /// [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn pending_rpc_count(&self) -> Result<usize, TransportError> {
        let now = monotonic_now();
        let mut state = self.shared.lock_state()?;
        state.waiters.retain(|w| now < w.deadline);
        Ok(state.waiters.len())
    }

    /// Registers a bounded listener, rejecting invalid filters, duplicates, and capacity overflow
    /// before performing any heap allocation.
    ///
    /// # Errors
    ///
    /// * [`TransportError::InvalidFilter`] if `source_filter` and `sink_filter` are not a valid
    ///   uProtocol [`MessageFilter`].
    /// * [`TransportError::DuplicateListener`] if an equivalent resolved filter is already active.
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
            slot.filter
                .resolved_eq(&filter, &self.shared.local_authority)
        }) {
            return Err(TransportError::DuplicateListener);
        }
        if state.listeners.len() >= self.shared.config.max_listeners {
            return Err(TransportError::ListenerCapacityExceeded);
        }
        let id = state
            .next_listener_id
            .checked_add(1)
            .ok_or(TransportError::ListenerCapacityExceeded)?;
        state.next_listener_id = id;

        reserve_bounded_vec(&mut state.listeners, self.shared.config.max_listeners);
        state.listeners.push(ListenerSlot {
            id,
            filter,
            queue: VecDeque::new(),
            receiver_alive: true,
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
    /// # Errors
    ///
    /// * [`TransportError::PayloadTooLarge`] if payload exceeds [`TransportConfig::max_payload_bytes`].
    /// * [`TransportError::InvalidMessage`] if `msg` is not a valid `Publish` message or has an
    ///   unrepresentable TTL deadline.
    /// * [`TransportError::QueueFull`] if any matching listener queue is full (atomic: no partial
    ///   fan-out occurs).
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn publish(&self, msg: UMessage) -> Result<usize, TransportError> {
        self.deliver_uncorrelated(msg, UMessageType::Publish, false)
    }

    /// Sends a `Notification` message to all matching active listeners.
    ///
    /// # Errors
    ///
    /// * [`TransportError::PayloadTooLarge`] if payload exceeds [`TransportConfig::max_payload_bytes`].
    /// * [`TransportError::InvalidMessage`] if `msg` is not a valid `Notification` message.
    /// * [`TransportError::QueueFull`] if any matching listener queue is full (atomic).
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
        let now = monotonic_now();
        let deadline = now
            .checked_add(Duration::from_millis(u64::from(ttl_ms)))
            .ok_or(TransportError::InvalidMessage("TTL overflow"))?;
        let request_id = attrs.id();
        let expected_responder = sink.clone();
        let expected_caller = attrs.source().clone();

        let mut state = self.shared.lock_state()?;
        state.waiters.retain(|w| now < w.deadline);

        if state.waiters.iter().any(|w| w.request_id == request_id) {
            return Err(TransportError::DuplicateRequestId);
        }
        if state.waiters.len() >= self.shared.config.max_pending_rpcs {
            return Err(TransportError::RpcCapacityExceeded);
        }

        let max_q = self.shared.config.max_queue_len;
        let match_count = check_matching_queues(
            &mut state.listeners,
            &self.shared.local_authority,
            attrs,
            now,
            max_q,
        )?;
        if match_count == 0 {
            return Err(TransportError::NoMatchingListener);
        }

        reserve_bounded_vec(&mut state.waiters, self.shared.config.max_pending_rpcs);
        state.waiters.push(RpcWaiterSlot {
            request_id,
            expected_responder,
            expected_caller,
            deadline,
            response: None,
        });

        enqueue_matching(
            &mut state.listeners,
            &self.shared.local_authority,
            msg,
            Some(deadline),
            match_count,
            max_q,
        );
        self.shared.listener_cv.notify_all();

        Ok(RpcWaiter {
            shared: Arc::clone(&self.shared),
            request_id,
            deadline,
            completed: false,
        })
    }

    /// Correlates a single `Response` message to a live pending RPC request.
    ///
    /// # Errors
    ///
    /// * [`TransportError::PayloadTooLarge`] if payload exceeds [`TransportConfig::max_payload_bytes`].
    /// * [`TransportError::InvalidMessage`] if `msg` is not a valid `Response` with sink and reqid.
    /// * [`TransportError::NoMatchingRequest`] if no pending RPC waiter matches `reqid`.
    /// * [`TransportError::Expired`] if the correlated request TTL has already elapsed.
    /// * [`TransportError::CorrelationMismatch`] if response endpoints do not match the request.
    /// * [`TransportError::DuplicateResponse`] if a response was already correlated for `reqid`.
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
        let now = monotonic_now();
        let own_deadline = compute_optional_deadline(now, attrs.ttl())?;

        let mut state = self.shared.lock_state()?;
        let Some(idx) = state.waiters.iter().position(|w| w.request_id == reqid) else {
            return Err(TransportError::NoMatchingRequest);
        };

        let is_expired = state.waiters.get(idx).is_some_and(|w| now >= w.deadline);
        if is_expired {
            state.waiters.swap_remove(idx);
            self.shared.rpc_cv.notify_all();
            return Err(TransportError::Expired);
        }

        let Some(waiter) = state.waiters.get_mut(idx) else {
            return Err(TransportError::NoMatchingRequest);
        };
        if attrs.source() != &waiter.expected_responder || sink != &waiter.expected_caller {
            return Err(TransportError::CorrelationMismatch);
        }
        if waiter.response.is_some() {
            return Err(TransportError::DuplicateResponse);
        }

        let effective_deadline =
            own_deadline.map_or(waiter.deadline, |resp_dl| resp_dl.min(waiter.deadline));
        waiter.response = Some(QueuedMessage {
            message: msg,
            deadline: Some(effective_deadline),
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
        let now = monotonic_now();
        let deadline = compute_optional_deadline(now, attrs.ttl())?;
        let mut state = self.shared.lock_state()?;
        let max_q = self.shared.config.max_queue_len;
        let match_count = check_matching_queues(
            &mut state.listeners,
            &self.shared.local_authority,
            attrs,
            now,
            max_q,
        )?;
        if match_count == 0 {
            return Ok(0);
        }
        enqueue_matching(
            &mut state.listeners,
            &self.shared.local_authority,
            msg,
            deadline,
            match_count,
            max_q,
        );
        self.shared.listener_cv.notify_all();
        Ok(match_count)
    }
}

/// RAII listener registration guard. Revoking or dropping unregisters the listener and wakes
/// any parked [`ListenerReceiver`] cleanly.
#[derive(Debug)]
#[must_use = "dropping ListenerGuard immediately unregisters the listener"]
pub struct ListenerGuard {
    shared: Arc<Shared>,
    id: u64,
    active: bool,
}

impl ListenerGuard {
    /// Returns the monotonic registration ID of this listener.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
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

/// Bounded message receiver paired with a [`ListenerGuard`].
#[derive(Debug)]
#[must_use]
pub struct ListenerReceiver {
    shared: Arc<Shared>,
    id: u64,
}

impl ListenerReceiver {
    /// Attempts to dequeue the next fresh message without blocking, checking TTL before dequeue.
    ///
    /// # Errors
    ///
    /// * [`TransportError::ListenerClosed`] if the paired [`ListenerGuard`] was dropped or revoked.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn try_recv(&self) -> Result<Option<UMessage>, TransportError> {
        let mut state = self.shared.lock_state()?;
        poll_listener_locked(&mut state, self.id, monotonic_now())
    }

    /// Blocks until a fresh message arrives or the paired [`ListenerGuard`] is dropped or revoked.
    ///
    /// # Errors
    ///
    /// * [`TransportError::ListenerClosed`] if the paired [`ListenerGuard`] was dropped or revoked.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv(&self) -> Result<UMessage, TransportError> {
        self.recv_until(None)
    }

    /// Blocks up to `timeout` until a fresh message arrives or the listener is revoked.
    ///
    /// # Errors
    ///
    /// * [`TransportError::Timeout`] if `timeout` elapses before a fresh message arrives.
    /// * [`TransportError::ListenerClosed`] if the paired [`ListenerGuard`] was dropped or revoked.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<UMessage, TransportError> {
        self.recv_until(monotonic_now().checked_add(timeout))
    }

    fn recv_until(&self, deadline: Option<Instant>) -> Result<UMessage, TransportError> {
        let mut state = self.shared.lock_state()?;
        loop {
            let now = monotonic_now();
            if let Some(msg) = poll_listener_locked(&mut state, self.id, now)? {
                return Ok(msg);
            }
            state = match deadline {
                None => self
                    .shared
                    .listener_cv
                    .wait(state)
                    .map_err(|_| TransportError::Poisoned)?,
                Some(dl) if now >= dl => return Err(TransportError::Timeout),
                Some(dl) => wait_timeout(
                    &self.shared.listener_cv,
                    state,
                    dl.saturating_duration_since(now),
                )?,
            };
        }
    }
}

impl Drop for ListenerReceiver {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.state.lock()
            && let Some(slot) = state.listeners.iter_mut().find(|slot| slot.id == self.id)
        {
            slot.receiver_alive = false;
            slot.queue.clear();
        }
    }
}

/// Single-response RPC correlation handle enforcing TTL freshness before dequeue.
#[derive(Debug)]
#[must_use]
pub struct RpcWaiter {
    shared: Arc<Shared>,
    request_id: UUID,
    deadline: Instant,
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
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn try_recv(&mut self) -> Result<Option<UMessage>, TransportError> {
        self.try_recv_at(monotonic_now())
    }

    /// Waits up to the request TTL for a fresh correlated response.
    ///
    /// # Errors
    ///
    /// * [`TransportError::Expired`] if the request or response TTL elapses before dequeue.
    /// * [`TransportError::AlreadyCompleted`] if this waiter already completed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv(mut self) -> Result<UMessage, TransportError> {
        self.recv_until(self.deadline)
    }

    /// Waits up to `min(timeout, remaining TTL)` for a fresh correlated response.
    ///
    /// # Errors
    ///
    /// * [`TransportError::Timeout`] if `timeout` elapses before the request TTL expires.
    /// * [`TransportError::Expired`] if the request or response TTL elapses before dequeue.
    /// * [`TransportError::AlreadyCompleted`] if this waiter already completed.
    /// * [`TransportError::Poisoned`] if the internal state lock is poisoned.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<UMessage, TransportError> {
        let wait_deadline = monotonic_now()
            .checked_add(timeout)
            .map_or(self.deadline, |d| d.min(self.deadline));
        self.recv_until(wait_deadline)
    }

    fn recv_until(&mut self, wait_deadline: Instant) -> Result<UMessage, TransportError> {
        if self.completed {
            return Err(TransportError::AlreadyCompleted);
        }
        let mut state = self.shared.lock_state()?;
        loop {
            let now = monotonic_now();
            if let Some(msg) = poll_waiter_state(
                &mut state,
                self.request_id,
                self.deadline,
                now,
                &mut self.completed,
            )? {
                return Ok(msg);
            }
            if now >= wait_deadline {
                return Err(TransportError::Timeout);
            }
            let remaining = wait_deadline.saturating_duration_since(now);
            state = wait_timeout(&self.shared.rpc_cv, state, remaining)?;
        }
    }

    fn try_recv_at(&mut self, now: Instant) -> Result<Option<UMessage>, TransportError> {
        if self.completed {
            return Err(TransportError::AlreadyCompleted);
        }
        let mut state = self.shared.lock_state()?;
        poll_waiter_state(
            &mut state,
            self.request_id,
            self.deadline,
            now,
            &mut self.completed,
        )
    }
}

impl Drop for RpcWaiter {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        self.completed = true;
        if let Ok(mut state) = self.shared.state.lock() {
            remove_waiter(&mut state, self.request_id);
        }
    }
}

fn compute_optional_deadline(now: Instant, ttl_ms: u32) -> Result<Option<Instant>, TransportError> {
    if ttl_ms == 0 {
        return Ok(None);
    }
    now.checked_add(Duration::from_millis(u64::from(ttl_ms)))
        .map(Some)
        .ok_or(TransportError::InvalidMessage("TTL overflow"))
}

fn check_matching_queues(
    listeners: &mut [ListenerSlot],
    local: &LocalAuthority,
    attrs: &UAttributes,
    now: Instant,
    max_queue_len: usize,
) -> Result<usize, TransportError> {
    let mut matched = 0usize;
    for slot in listeners.iter_mut() {
        if slot.receiver_alive && slot.filter.accepts(local, attrs) {
            slot.queue.retain(|q| !q.is_expired(now));
            if slot.queue.len() >= max_queue_len {
                return Err(TransportError::QueueFull);
            }
            matched = matched
                .checked_add(1)
                .ok_or(TransportError::ListenerCapacityExceeded)?;
        }
    }
    Ok(matched)
}

fn enqueue_matching(
    listeners: &mut [ListenerSlot],
    local: &LocalAuthority,
    msg: UMessage,
    deadline: Option<Instant>,
    match_count: usize,
    max_queue_len: usize,
) {
    let mut remaining = match_count;
    let mut msg = Some(msg);
    for slot in listeners.iter_mut() {
        let Some(ref current) = msg else {
            break;
        };
        if slot.receiver_alive && slot.filter.accepts(local, current.attributes()) {
            remaining = remaining.saturating_sub(1);
            let delivered = if remaining == 0 {
                match msg.take() {
                    Some(m) => m,
                    None => break,
                }
            } else {
                current.clone()
            };
            reserve_bounded_deque(&mut slot.queue, max_queue_len);
            slot.queue.push_back(QueuedMessage {
                message: delivered,
                deadline,
            });
        }
    }
}

fn poll_listener_locked(
    state: &mut State,
    listener_id: u64,
    now: Instant,
) -> Result<Option<UMessage>, TransportError> {
    let Some(slot) = state.listeners.iter_mut().find(|l| l.id == listener_id) else {
        return Err(TransportError::ListenerClosed);
    };
    while let Some(front) = slot.queue.front() {
        if front.is_expired(now) {
            slot.queue.pop_front();
        } else {
            return Ok(slot.queue.pop_front().map(|q| q.message));
        }
    }
    Ok(None)
}

fn poll_waiter_state(
    state: &mut State,
    request_id: UUID,
    request_deadline: Instant,
    now: Instant,
    completed: &mut bool,
) -> Result<Option<UMessage>, TransportError> {
    // Check request TTL freshness BEFORE dequeuing any response.
    if now >= request_deadline {
        remove_waiter(state, request_id);
        *completed = true;
        return Err(TransportError::Expired);
    }
    let Some(idx) = state
        .waiters
        .iter()
        .position(|w| w.request_id == request_id)
    else {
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

fn remove_listener(state: &mut State, id: u64) {
    if let Some(idx) = state.listeners.iter().position(|slot| slot.id == id) {
        state.listeners.swap_remove(idx);
    }
}

fn remove_waiter(state: &mut State, request_id: UUID) {
    if let Some(idx) = state
        .waiters
        .iter()
        .position(|w| w.request_id == request_id)
    {
        state.waiters.swap_remove(idx);
    }
}

fn reserve_bounded_vec<T>(vec: &mut Vec<T>, max_cap: usize) {
    if vec.len() == vec.capacity() {
        let add = vec.capacity().max(1).min(max_cap.saturating_sub(vec.len()));
        if add > 0 {
            vec.reserve_exact(add);
        }
    }
}

fn reserve_bounded_deque<T>(deque: &mut VecDeque<T>, max_cap: usize) {
    if deque.len() == deque.capacity() {
        let add = deque
            .capacity()
            .max(1)
            .min(max_cap.saturating_sub(deque.len()));
        if add > 0 {
            deque.reserve_exact(add);
        }
    }
}

#[cfg(test)]
mod tests;
