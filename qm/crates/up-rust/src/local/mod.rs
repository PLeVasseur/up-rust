// SPDX-License-Identifier: Apache-2.0
//! An in-process transport that implements all three capabilities.
//!
//! [`InMemoryTransport`] is a bounded loopback for tests, examples and composition inside one process:
//! what it sends goes to its own listeners and queues. It holds no lock while a listener, a destructor
//! or a slot closure runs, so a callback may call back into the transport.

mod pool;

use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::platform::{MonotonicClock, StdMonotonicClock, SystemWallClock, WallClock};

use up_core::frame::{AdmissionPath, TransportOrigin};
use up_core::transport::ServiceReport;
use up_core::{AuthorityName, RouteDirection, RouteHandle, RouteSetup, UCode, UUri};

use crate::message::UMessage;
use crate::status::UStatus;
use crate::transport::spi::{
    self, FillRefused, LoanPort, LoanToken, ReservationPort, ReservationTicket, TokenRefused,
};
use crate::transport::{
    BoxFuture, CommitError, CommitReceipt, ListenerGuard, LoanRequest, LocalAuthority,
    LocalAuthorityError, MessageFilter, OwnedFrame, OwnedReservation, OwnedRouteConfig,
    OwnedSendError, ReadLoan, RxLoanPoll, SendFuture, TransportId, TransportIdentity, UListener,
    UOwnedTransport, UTransport, UZeroCopyByteTransport, WriteLoan, ZeroCopyDomain,
};

use crate::transport::spi::ServiceOwner;
pub use pool::ZeroCopyPool;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refuse<T>(code: UCode, message: &str) -> Result<T, UStatus> {
    Err(UStatus::fail(code, message))
}

/// The first origin of an in-memory transport. Origins below it are free for the integrator, who picks
/// them for transports over an `up-core` engine.
const FIRST_ORIGIN: u32 = 0x8000_0000;

/// Each instance has its own origin, so none accepts a route handle of another.
/// `0` is the exhaustion sentinel after issuing `u32::MAX` (never wraps into `0..FIRST_ORIGIN`).
static NEXT_ORIGIN: AtomicU32 = AtomicU32::new(FIRST_ORIGIN);

fn issue_origin(next: &AtomicU32) -> Result<TransportOrigin, UStatus> {
    let mut cur = next.load(Ordering::Relaxed);
    loop {
        if cur < FIRST_ORIGIN {
            return Err(UStatus::fail(
                UCode::ResourceExhausted,
                "transport origin space exhausted",
            ));
        }
        let updated = cur.checked_add(1).unwrap_or(0);
        match next.compare_exchange_weak(cur, updated, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(issued) => return Ok(TransportOrigin(issued)),
            Err(observed) => cur = observed,
        }
    }
}

/// Maximum queued messages per classic mailbox or pull queue.
pub type QueueDepth = usize;
/// Maximum concurrent listener registrations.
pub type ListenerLimit = usize;
/// Maximum observers per waiter table.
pub type WaiterLimit = usize;

/// Independent bounds for the classic transport. Each mailbox has separate
/// tables for delivery, contention and join waits. The service table and
/// peer edge budget each have the same observer bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InMemoryConfig {
    /// Queue depth per mailbox and for pull.
    pub depth: QueueDepth,
    /// Registration directory size.
    pub listeners: ListenerLimit,
    /// Positive bound per observer table.
    pub waiters: WaiterLimit,
}
impl Default for InMemoryConfig {
    fn default() -> Self {
        Self {
            depth: InMemoryTransport::DEFAULT_CAPACITY,
            listeners: InMemoryTransport::DEFAULT_LISTENERS,
            waiters: InMemoryTransport::DEFAULT_WAITERS,
        }
    }
}

/// Observable accounting counters for classic delivery on [`InMemoryTransport`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClassicMetrics {
    /// Queued messages dropped because their TTL expired before delivery or pull.
    pub expired_messages: u64,
    /// Missing required wall-clock reads.
    pub clock_faults: u64,
    /// Invalid external regions rejected after a listener batch was accepted.
    pub invalid_payloads: u64,
    /// Queued listener messages dropped when a mailbox closed during `unregister_listener`.
    pub closed_dropped_messages: u64,
}

/// Unified directory entry distinguishing owned and zero-copy routes under one transport origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RouteSlot {
    Owned(usize),
    Loan(usize, u32),
    Vacant(usize, u32),
}

/// A bounded loopback transport with all three capabilities under one [`TransportId`].
///
/// * **Classic**: a message goes to every matching non-closing listener registration, and is queued
///   for [`receive`](UTransport::receive) **only** when zero matching non-closing listeners exist
///   (an intentional local-loopback policy that prevents unbounded pull-queue growth when listeners
///   consume traffic; documented divergence from literal Lean `arrive`). Each queue holds at most
///   `capacity` messages, and a message that does not fit into all of its queues is refused and
///   delivered to nobody.
/// * **Owned**: [`prepare_owned_route`](Self::prepare_owned_route), then reserve, commit and receive.
/// * **Zero-copy**: [`prepare_loan_route`](Self::prepare_loan_route); the slots come from a
///   [`ZeroCopyPool`].
///
/// Its route handles have [`TransportOrigin`]s from `0x8000_0000` up, allocated without wrapping.
/// Give other transports lower origins.
///
/// It has no thread of its own. The future that sends runs the callbacks. When it is dropped before
/// they are done, the next `send` to the same listener, [`deliver_pending`](Self::deliver_pending),
/// or an owner task calling [`service_once`](Self::service_once) goes on with them. Receiving never
/// waits.
///
/// ```
/// use up_rust::{EncodingId, InMemoryTransport, TransportId, UAttributes, UMessage, UTransport};
/// use up_rust::{UUri};
/// # use std::future::Future;
/// # use std::pin::pin;
/// # use std::sync::Arc;
/// # use std::task::{Context, Poll, Wake, Waker};
/// # struct ThreadWake(std::thread::Thread);
/// # impl Wake for ThreadWake {
/// #     fn wake(self: Arc<Self>) { self.0.unpark(); }
/// #     fn wake_by_ref(self: &Arc<Self>) { self.0.unpark(); }
/// # }
/// # fn block_on<F: Future>(future: F) -> F::Output {
/// #     let waker = Waker::from(Arc::new(ThreadWake(std::thread::current())));
/// #     let mut cx = Context::from_waker(&waker);
/// #     let mut future = pin!(future);
/// #     loop {
/// #         match future.as_mut().poll(&mut cx) {
/// #             Poll::Ready(out) => return out,
/// #             Poll::Pending => std::thread::park(),
/// #         }
/// #     }
/// # }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let bus = InMemoryTransport::try_new(TransportId(9))?;
/// let topic: UUri = "/10AB/1/1/8001".parse()?;
/// let header = UAttributes::publish(up_rust::UUID::from_words(0x0190_e4c3_1a2b_7000,0x8000_0000_0000_0001), topic.clone())?;
/// let message = UMessage::from_parts(header.with_encoding(EncodingId(1)), Some(b"hi".to_vec()))?;
///
/// block_on(bus.send(message.clone()))?;
/// assert_eq!(block_on(bus.receive(&topic, None))?, message);
/// # Ok(())
/// # }
/// ```
///
/// ```compile_fail,E0277
/// fn assert_clone<T: Clone>() {}
/// assert_clone::<up_rust::InMemoryTransport>();
/// ```
pub struct InMemoryTransport {
    id: TransportId,
    origin: TransportOrigin,
    authority: LocalAuthority,
    capacity: usize,
    classic: Arc<ServiceOwner>,
    ticks: Arc<dyn MonotonicClock>,
    /// Lock ordering: `route_directory` -> (`owned` | `loan_routes`) -> `pool.state`.
    route_directory: Mutex<Vec<RouteSlot>>,
    owned: Mutex<Owned>,
    loan_routes: Mutex<Vec<LoanRoute>>,
    pool: Arc<ZeroCopyPool>,
}

struct LoanRoute {
    setup: RouteSetup,
    identity: Option<Arc<crate::typed::BindingIdentity>>,
}

struct OwnedRoute {
    config: OwnedRouteConfig,
    frames: VecDeque<OwnedFrame>,
    open_reservations: usize,
    reserved_bytes: u64,
}

struct OpenReservation {
    route_index: usize,
    reserved_bytes: u64,
}

#[derive(Default)]
struct Owned {
    routes: Vec<OwnedRoute>,
    /// The route and byte debit of each open reservation, by ticket key.
    reservations: BTreeMap<u64, OpenReservation>,
}

impl Owned {
    fn release_ticket(&mut self, key: u64) -> Option<usize> {
        let open = self.reservations.remove(&key)?;
        if let Some(route) = self.routes.get_mut(open.route_index) {
            route.open_reservations = route.open_reservations.saturating_sub(1);
            route.reserved_bytes = route.reserved_bytes.saturating_sub(open.reserved_bytes);
        }
        Some(open.route_index)
    }
}

impl InMemoryTransport {
    /// The queue bound of [`InMemoryTransport::try_new`].
    pub const DEFAULT_CAPACITY: usize = 64;
    /// Default registration limit.
    pub const DEFAULT_LISTENERS: usize = 1024;
    /// Default per-table observer limit.
    pub const DEFAULT_WAITERS: usize = 1024;
    /// Configure all classic limits with the default pool and platform.
    /// # Errors
    /// Zero waiter limit or exhausted allocation or identity capacity.
    pub fn with_limits(id: TransportId, config: InMemoryConfig) -> Result<Self, UStatus> {
        Self::try_configured(
            id,
            config,
            ZeroCopyPool::try_new(Self::DEFAULT_SLOTS, Self::DEFAULT_SLOT_SIZE)?,
            Arc::new(SystemWallClock),
            Arc::new(StdMonotonicClock::new()),
        )
    }
    /// The slots in the pool of [`InMemoryTransport::try_new`].
    pub const DEFAULT_SLOTS: usize = 4;
    /// The slot size in the pool of [`InMemoryTransport::try_new`], in bytes.
    pub const DEFAULT_SLOT_SIZE: usize = 1024;

    /// A transport with the default bounds and a pool of its own.
    ///
    /// # Errors
    ///
    /// `RESOURCE_EXHAUSTED` if pool/queue allocation fails or the process origin/domain space is
    /// exhausted.
    pub fn try_new(id: TransportId) -> Result<Self, UStatus> {
        let pool = ZeroCopyPool::try_new(Self::DEFAULT_SLOTS, Self::DEFAULT_SLOT_SIZE)?;
        InMemoryTransport::try_with_pool(id, Self::DEFAULT_CAPACITY, pool)
    }

    /// A transport whose classic queues hold `capacity` messages and whose loans come from `pool`.
    /// Transports that share a pool share its domain.
    ///
    /// # Errors
    ///
    /// `RESOURCE_EXHAUSTED` if classic queue pre-allocation fails or the origin space is exhausted.
    pub fn try_with_pool(
        id: TransportId,
        capacity: usize,
        pool: Arc<ZeroCopyPool>,
    ) -> Result<Self, UStatus> {
        Self::try_with_pool_and_clocks(
            id,
            capacity,
            pool,
            Arc::new(SystemWallClock),
            Arc::new(StdMonotonicClock::new()),
        )
    }
    /// Use a supplied wall clock and default pool.
    /// # Errors
    /// As [`Self::try_new`].
    pub fn try_new_with_clock(id: TransportId, wall: Arc<dyn WallClock>) -> Result<Self, UStatus> {
        Self::try_with_pool_and_clocks(
            id,
            Self::DEFAULT_CAPACITY,
            ZeroCopyPool::try_new(Self::DEFAULT_SLOTS, Self::DEFAULT_SLOT_SIZE)?,
            wall,
            Arc::new(StdMonotonicClock::new()),
        )
    }
    /// Use independent wall and monotonic sources. The caller schedules service ticks.
    /// # Errors
    /// The bounded queues or process origin cannot be allocated.
    pub fn try_with_pool_and_clocks(
        id: TransportId,
        capacity: usize,
        pool: Arc<ZeroCopyPool>,
        wall: Arc<dyn WallClock>,
        ticks: Arc<dyn MonotonicClock>,
    ) -> Result<Self, UStatus> {
        Self::try_configured(
            id,
            InMemoryConfig {
                depth: capacity,
                ..InMemoryConfig::default()
            },
            pool,
            wall,
            ticks,
        )
    }

    /// Choose independent limits, shared pool and platform.
    /// # Errors
    /// Zero waiter limit or exhausted allocation or identity capacity.
    pub fn try_configured(
        id: TransportId,
        config: InMemoryConfig,
        pool: Arc<ZeroCopyPool>,
        wall: Arc<dyn WallClock>,
        ticks: Arc<dyn MonotonicClock>,
    ) -> Result<Self, UStatus> {
        let capacity = config.depth;
        let classic = ServiceOwner::with_clock(capacity, config.listeners, config.waiters, wall)?;
        let origin = issue_origin(&NEXT_ORIGIN)?;
        Ok(Self {
            id,
            origin,
            authority: LocalAuthority::unnamed(),
            capacity,
            classic,
            ticks,
            route_directory: Mutex::default(),
            owned: Mutex::default(),
            loan_routes: Mutex::default(),
            pool,
        })
    }

    /// The same transport on the validated device `authority`, which an empty authority then means.
    /// See [`MessageFilter::accepts`].
    #[must_use]
    pub fn with_local_authority(mut self, authority: LocalAuthority) -> Self {
        self.authority = authority;
        self
    }

    /// Validates `authority` as a concrete or unnamed [`LocalAuthority`] and binds it to this
    /// transport.
    ///
    /// # Errors
    ///
    /// [`LocalAuthorityError::Wildcard`] for `"*"` or [`LocalAuthorityError::Invalid`] for an
    /// invalid authority name.
    pub fn try_with_local_authority(
        self,
        authority: AuthorityName,
    ) -> Result<Self, LocalAuthorityError> {
        let validated = LocalAuthority::new(authority)?;
        Ok(self.with_local_authority(validated))
    }

    /// The validated local authority bound to this transport.
    #[must_use = "borrows the local authority"]
    pub fn local_authority(&self) -> &LocalAuthority {
        &self.authority
    }

    /// The pool behind the zero-copy capability.
    #[must_use]
    pub fn pool(&self) -> &Arc<ZeroCopyPool> {
        &self.pool
    }

    /// Current classic expiry and close-drop accounting counters.
    #[must_use]
    pub fn metrics(&self) -> ClassicMetrics {
        let (expired_messages, closed_dropped_messages, clock_faults, invalid_payloads) =
            self.classic.metrics.snapshot();
        ClassicMetrics {
            expired_messages,
            closed_dropped_messages,
            clock_faults,
            invalid_payloads,
        }
    }
    /// Active listener and service waiters.
    #[must_use]
    pub fn active_waiter_count(&self) -> usize {
        self.classic.active_waiter_count()
    }
    /// Self-removed callbacks awaiting retirement.
    #[must_use]
    pub fn leaving_count(&self) -> usize {
        self.classic.leaving()
    }
    /// Whether this endpoint issued the registration.
    #[must_use]
    pub fn owns_listener(&self, guard: &ListenerGuard) -> bool {
        self.classic.owns(guard)
    }
    /// Relative service time. A read does not arm a timer.
    #[must_use]
    pub fn tick_ms(&self) -> Option<u64> {
        self.ticks.tick_ms()
    }
    fn fresh(&self, header: &crate::UAttributes) -> Result<(), UStatus> {
        self.classic.metrics.fresh(header, &*self.classic.wall)
    }

    /// Reclaims up to `work_limit` zero-copy slots held as deferred return debt in the backing pool.
    #[must_use]
    pub fn service_returns(&self, work_limit: usize) -> usize {
        self.pool.service_returns(work_limit)
    }

    /// Prepares a route for the owned capability.
    ///
    /// Pre-allocates the receive queue and reservation capacity so steady-state `commit` never
    /// allocates and each `reserve_owned` step runs in `O(1)` (`1 <= work_limit`).
    ///
    /// # Errors
    ///
    /// `UNIMPLEMENTED` unless the route is [`RouteDirection::Bidirectional`], or
    /// `RESOURCE_EXHAUSTED` when route handles or backing storage cannot be allocated.
    pub fn prepare_owned_route(&self, config: OwnedRouteConfig) -> Result<RouteHandle, UStatus> {
        if config.direction() != RouteDirection::Bidirectional {
            return refuse(UCode::Unimplemented, "a loopback route has both directions");
        }
        let budget = config.budget();
        let recv_cap = usize::try_from(budget.receiver_limit())
            .map_err(|_| UStatus::fail(UCode::ResourceExhausted, "receiver limit exceeds usize"))?;
        let _send_cap = usize::try_from(budget.sender_limit())
            .map_err(|_| UStatus::fail(UCode::ResourceExhausted, "sender limit exceeds usize"))?;
        let mut frames = VecDeque::new();
        frames.try_reserve_exact(recv_cap).map_err(|_| {
            UStatus::fail(
                UCode::ResourceExhausted,
                "cannot pre-allocate owned route queue",
            )
        })?;

        let mut dir = lock(&self.route_directory);
        let dir_u32 = u32::try_from(dir.len())
            .map_err(|_| UStatus::fail(UCode::ResourceExhausted, "too many routes"))?;
        let mut owned = lock(&self.owned);
        owned.routes.try_reserve(1).map_err(|_| {
            UStatus::fail(
                UCode::ResourceExhausted,
                "cannot pre-allocate owned route slot",
            )
        })?;
        dir.try_reserve(1).map_err(|_| {
            UStatus::fail(
                UCode::ResourceExhausted,
                "cannot pre-allocate route directory entry",
            )
        })?;
        let owned_index = owned.routes.len();
        owned.routes.push(OwnedRoute {
            config,
            frames,
            open_reservations: 0,
            reserved_bytes: 0,
        });
        dir.push(RouteSlot::Owned(owned_index));
        Ok(RouteHandle::new(self.origin, dir_u32, 0))
    }

    /// Prepares a route for the zero-copy capability. A frame that is committed on a route is received
    /// on the same route.
    ///
    /// # Errors
    ///
    /// `UNIMPLEMENTED` unless the route is [`RouteDirection::Bidirectional`] and reads in place
    /// ([`AdmissionPath::DirectTrustedSealed`]), `INVALID_ARGUMENT` when its longest payload does not
    /// fit a slot, or `RESOURCE_EXHAUSTED` if the route handle or queue cannot be allocated.
    pub fn prepare_loan_route(&self, setup: RouteSetup) -> Result<RouteHandle, UStatus> {
        self.prepare_route(setup, None)
    }

    pub(crate) fn prepare_route(
        &self,
        setup: RouteSetup,
        identity: Option<Arc<crate::typed::BindingIdentity>>,
    ) -> Result<RouteHandle, UStatus> {
        if setup.direction() != RouteDirection::Bidirectional {
            return refuse(UCode::Unimplemented, "a loopback route has both directions");
        }
        if setup.path() != AdmissionPath::DirectTrustedSealed {
            return refuse(UCode::Unimplemented, "this pool only reads in place");
        }
        if usize::try_from(setup.max_payload_len()).unwrap_or(usize::MAX) > self.pool.slot_size() {
            return refuse(UCode::InvalidArgument, "the route's payload exceeds a slot");
        }
        let mut dir = lock(&self.route_directory);
        let dir_u32 = u32::try_from(dir.len())
            .map_err(|_| UStatus::fail(UCode::ResourceExhausted, "too many routes"))?;
        let mut routes = lock(&self.loan_routes);
        for (index, slot) in dir.iter_mut().enumerate() {
            if let RouteSlot::Vacant(loan_index, generation) = *slot
                && let Some(next) = generation.checked_add(1)
            {
                let entry = routes.get_mut(loan_index).ok_or_else(unknown_route)?;
                let index = u32::try_from(index).map_err(|_| unknown_route())?;
                let handle = RouteHandle::new(self.origin, index, next);
                self.pool.prepare_route_queue(handle)?;
                *entry = LoanRoute { setup, identity };
                *slot = RouteSlot::Loan(loan_index, next);
                return Ok(handle);
            }
        }
        let handle = RouteHandle::new(self.origin, dir_u32, 0);
        routes.try_reserve(1).map_err(|_| {
            UStatus::fail(
                UCode::ResourceExhausted,
                "cannot pre-allocate loan route entry",
            )
        })?;
        dir.try_reserve(1).map_err(|_| {
            UStatus::fail(
                UCode::ResourceExhausted,
                "cannot pre-allocate route directory entry",
            )
        })?;
        self.pool.prepare_route_queue(handle)?;
        let loan_index = routes.len();
        routes.push(LoanRoute { setup, identity });
        dir.push(RouteSlot::Loan(loan_index, 0));
        Ok(handle)
    }

    /// Retires an idle zero-copy route. A reused index receives a fresh generation.
    /// No queued frame or outstanding grant is discarded.
    ///
    /// # Errors
    ///
    /// `NOT_FOUND` for foreign, stale or non-loan handles. `FAILED_PRECONDITION`
    /// until all writes, queued frames, reads and deferred returns have settled.
    pub fn close_route(&self, route: RouteHandle) -> Result<(), UStatus> {
        if route.origin() != self.origin {
            return Err(unknown_route());
        }
        let index = usize::try_from(route.index()).map_err(|_| unknown_route())?;
        let mut dir = lock(&self.route_directory);
        let slot = dir.get_mut(index).ok_or_else(unknown_route)?;
        let RouteSlot::Loan(loan_index, generation) = *slot else {
            return Err(unknown_route());
        };
        if generation != route.generation() {
            return Err(unknown_route());
        }
        self.pool.close_route_queue(route)?;
        *slot = RouteSlot::Vacant(loan_index, generation);
        Ok(())
    }

    /// Drives admitted callbacks and retires closed generations.
    pub async fn deliver_pending(&self) {
        self.classic.deliver_pending().await;
    }
    /// Drive one service turn. A `false` result means no progress, including when
    /// every pending callback already has the maximum number of observers.
    /// Yield before retrying. Keep periodic sweeps scheduled for idle revocations.
    pub async fn service_once(&self) -> bool {
        self.classic.service_once().await
    }
    /// Number of messages on the pull queue.
    #[must_use]
    pub fn queued_messages(&self) -> usize {
        self.classic.queued()
    }

    /// The number of owned frames that wait for `receive_owned`, on all routes.
    #[must_use]
    pub fn queued_frames(&self) -> usize {
        let owned = lock(&self.owned);
        owned.routes.iter().map(|route| route.frames.len()).sum()
    }

    /// The number of owned reservations that are neither committed nor aborted.
    #[must_use]
    pub fn outstanding_reservations(&self) -> usize {
        lock(&self.owned).reservations.len()
    }

    /// Looks up an owned route index, rejecting loan routes and foreign handles with `NOT_FOUND`.
    fn owned_route_index(&self, route: RouteHandle) -> Result<usize, UStatus> {
        if route.origin() != self.origin {
            return Err(unknown_route());
        }
        let dir_index = usize::try_from(route.index()).map_err(|_| unknown_route())?;
        let dir = lock(&self.route_directory);
        match dir.get(dir_index) {
            Some(&RouteSlot::Owned(owned_index)) if route.generation() == 0 => Ok(owned_index),
            _ => Err(unknown_route()),
        }
    }

    /// Looks up a zero-copy route setup, rejecting owned routes and foreign handles with `NOT_FOUND`.
    fn loan_setup(&self, route: RouteHandle) -> Result<RouteSetup, UStatus> {
        self.lookup_loan_route(route, |entry| entry.setup)
    }

    fn lookup_loan_route<T>(
        &self,
        route: RouteHandle,
        inspect: impl FnOnce(&LoanRoute) -> T,
    ) -> Result<T, UStatus> {
        if route.origin() != self.origin {
            return Err(unknown_route());
        }
        let dir_index = usize::try_from(route.index()).map_err(|_| unknown_route())?;
        let dir = lock(&self.route_directory);
        let Some(&RouteSlot::Loan(loan_index, generation)) = dir.get(dir_index) else {
            return Err(unknown_route());
        };
        if generation != route.generation() {
            return Err(unknown_route());
        }
        let routes = lock(&self.loan_routes);
        routes
            .get(loan_index)
            .map(inspect)
            .ok_or_else(unknown_route)
    }

    // Capture the receiver itself. An owned send can hold the last transport
    // reference even when the listener keeps only a weak reference back to it.
    fn send_message<'a>(
        sender: impl std::ops::Deref<Target = Self> + Send + 'a,
        message: UMessage,
    ) -> SendFuture<'a> {
        let flag = Arc::new(AtomicBool::new(false));
        let observed = flag.clone();
        SendFuture::new(
            Box::pin(async move {
                sender
                    .classic
                    .publish(&sender.authority, message, &observed)
                    .map_err(CommitError::not_exposed)?
                    .await
                    .map_err(CommitError::not_exposed)
            }),
            flag,
        )
    }
}

fn unknown_route() -> UStatus {
    UStatus::fail(UCode::NotFound, "no such route on this transport")
}

fn nothing_queued() -> UStatus {
    UStatus::fail(UCode::Unavailable, "no frame is queued on this route")
}

impl Drop for InMemoryTransport {
    fn drop(&mut self) {
        // The pool may outlive this transport, and nobody else can receive these frames.
        self.pool.drop_queues(self.origin);
    }
}

impl fmt::Debug for InMemoryTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InMemoryTransport")
            .field("id", &self.id)
            .field("authority", &self.authority)
            .field("capacity", &self.capacity)
            .field("pool", &self.pool)
            .finish_non_exhaustive()
    }
}

impl TransportIdentity for InMemoryTransport {
    fn transport_id(&self) -> TransportId {
        self.id
    }
}

impl UTransport for InMemoryTransport {
    fn send(&self, message: UMessage) -> SendFuture<'_> {
        Self::send_message(self, message)
    }
    fn send_owned(self: Arc<Self>, message: UMessage) -> SendFuture<'static> {
        Self::send_message(self, message)
    }
    fn receive<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
    ) -> BoxFuture<'a, Result<UMessage, UStatus>> {
        Box::pin(async move {
            self.classic
                .receive(&self.authority, &MessageFilter::new(source, sink)?)
        })
    }
    fn register_listener<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
        listener: Arc<dyn UListener>,
    ) -> BoxFuture<'a, Result<ListenerGuard, UStatus>> {
        Box::pin(async move {
            let filter = MessageFilter::new(source, sink)?;
            self.classic
                .attach(&self.authority, filter, listener)
                .map(|(_, guard)| guard)
        })
    }
}

impl ReservationPort for InMemoryTransport {
    fn commit_reserved(
        &self,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'_>, OwnedSendError> {
        self.commit_reserved_now(ticket, frame)
    }
    fn commit_reserved_owned(
        self: std::sync::Arc<Self>,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'static>, OwnedSendError> {
        self.commit_reserved_now(ticket, frame)
    }

    fn abort_reserved(&self, ticket: ReservationTicket) {
        let _ = lock(&self.owned).release_ticket(ticket.key());
    }
}

/// Whether `count` has reached `limit`.
fn is_at(limit: u32, count: usize) -> bool {
    usize::try_from(limit).is_ok_and(|limit| count >= limit)
}

impl UOwnedTransport for InMemoryTransport {
    fn reserve_owned(
        &self,
        route: RouteHandle,
        payload_len: Option<usize>,
    ) -> BoxFuture<'_, Result<OwnedReservation<'_>, UStatus>> {
        Box::pin(async move {
            let index = self.owned_route_index(route)?;
            let mut owned = lock(&self.owned);
            let (budget, open, queued, reserved_bytes) = {
                let route = owned.routes.get(index).ok_or_else(unknown_route)?;
                (
                    route.config.budget(),
                    route.open_reservations,
                    route.frames.len(),
                    route.reserved_bytes,
                )
            };
            let longest = usize::try_from(budget.max_payload_bytes()).unwrap_or(usize::MAX);
            if payload_len.is_some_and(|len| len > longest) {
                return refuse(UCode::InvalidArgument, "the payload exceeds the route");
            }
            // Room is kept for the frame at the receiver, so a commit cannot fail for lack of it.
            // Step cost is O(1) per call (1 <= budget.work_limit()).
            let ahead = queued.saturating_add(open);
            if is_at(budget.sender_limit(), open) || is_at(budget.receiver_limit(), ahead) {
                return refuse(UCode::ResourceExhausted, "the route is full");
            }
            let req_bytes = payload_len
                .map(|len| u64::try_from(len).unwrap_or(u64::MAX))
                .unwrap_or(0);
            let Some(next_reserved_bytes) = reserved_bytes
                .checked_add(req_bytes)
                .filter(|&next| next <= budget.sender_backing_bytes())
            else {
                return refuse(
                    UCode::ResourceExhausted,
                    "sender backing byte budget exhausted",
                );
            };
            let ticket = ReservationTicket::try_issue(payload_len)?;
            owned.reservations.insert(
                ticket.key(),
                OpenReservation {
                    route_index: index,
                    reserved_bytes: req_bytes,
                },
            );
            if let Some(route) = owned.routes.get_mut(index) {
                route.open_reservations = route.open_reservations.saturating_add(1);
                route.reserved_bytes = next_reserved_bytes;
            }
            Ok(spi::owned_reservation(self, ticket))
        })
    }

    fn receive_owned(&self, route: RouteHandle) -> BoxFuture<'_, Result<OwnedFrame, UStatus>> {
        Box::pin(async move {
            let index = self.owned_route_index(route)?;
            let frame = {
                let mut owned = lock(&self.owned);
                owned
                    .routes
                    .get_mut(index)
                    .ok_or_else(unknown_route)?
                    .frames
                    .pop_front()
                    .ok_or_else(nothing_queued)?
            };
            frame.try_payload_len()?;
            self.fresh(frame.attributes())?;
            Ok(frame)
        })
    }
}

impl LoanPort for InMemoryTransport {
    fn fill_slot(
        &self,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut [u8]),
    ) -> Result<(), FillRefused> {
        self.pool.fill(self.origin, token, fill)
    }

    fn fill_slot_uninit(
        &self,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut dyn crate::transport::spi::ByteSink) -> bool,
    ) -> Result<usize, FillRefused> {
        let mut result = None;
        self.fill_slot(token, &mut |bytes| {
            result =
                crate::UninitWriteCursor::initialize_initialized(bytes, &mut |cursor| fill(cursor));
        })?;
        result.ok_or_else(|| FillRefused::Status(UCode::InvalidArgument.into()))
    }
    fn commit_slot(
        &self,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'_>, CommitError> {
        self.commit_slot_now(token, written)
    }
    fn commit_slot_owned(
        self: std::sync::Arc<Self>,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'static>, CommitError> {
        self.commit_slot_now(token, written)
    }

    fn abort_slot(&self, token: LoanToken) {
        // An unknown token has nothing to abort.
        let _refused = self.pool.release(self.origin, &token, true);
    }

    fn read_slot(
        &self,
        token: &LoanToken,
        visit: &mut dyn FnMut(Option<&[u8]>),
    ) -> Result<(), UStatus> {
        self.pool.read(self.origin, token, visit)
    }

    fn return_slot(&self, token: LoanToken) -> Result<(), TokenRefused> {
        match self.pool.release(self.origin, &token, false) {
            Ok(()) => Ok(()),
            Err(status) => Err(TokenRefused {
                status,
                token: Some(token),
            }),
        }
    }

    fn defer_return_slot(&self, token: LoanToken) {
        self.pool.defer_return(self.origin, &token);
    }

    fn adopt_slot(
        &self,
        domain: ZeroCopyDomain,
        token: LoanToken,
        route: RouteHandle,
    ) -> Result<(), TokenRefused> {
        let adopted = if domain == self.pool.domain() {
            self.lookup_loan_route(route, |entry| (entry.setup, entry.identity.clone()))
                .and_then(|(setup, identity)| {
                    self.pool.with_read_custody(&token, |header| {
                        self.fresh(header)?;
                        self.pool.adopt(&token, route, &setup, identity.as_deref())
                    })
                })
        } else {
            refuse(UCode::FailedPrecondition, "different zero-copy domains")
        };
        adopted.map_err(|status| TokenRefused {
            status,
            token: Some(token),
        })
    }
}

impl UZeroCopyByteTransport for InMemoryTransport {
    fn domain(&self) -> ZeroCopyDomain {
        self.pool.domain()
    }

    fn try_reserve_loan<'a>(&'a self, request: LoanRequest<'_>) -> Result<WriteLoan<'a>, UStatus> {
        let (setup, identity) = self.lookup_loan_route(request.route(), |entry| {
            (entry.setup, entry.identity.clone())
        })?;
        let longest = usize::try_from(setup.max_payload_len()).unwrap_or(usize::MAX);
        if identity.as_ref().is_some_and(|contract| {
            request.payload_len() != Some(longest) || !contract.matches_header(request.attributes())
        }) {
            return refuse(
                UCode::InvalidArgument,
                "reservation violates typed route contract",
            );
        }
        if request.payload_len().is_some_and(|len| len > longest) {
            return refuse(UCode::InvalidArgument, "the payload exceeds the route");
        }
        let token = self.pool.reserve(self.origin, &request, &setup, identity)?;
        Ok(spi::write_loan(self, token, &request))
    }

    fn reserve_loan<'a: 'r, 'r>(
        &'a self,
        request: LoanRequest<'r>,
    ) -> BoxFuture<'r, Result<WriteLoan<'a>, UStatus>> {
        Box::pin(async move { self.try_reserve_loan(request) })
    }

    fn receive_loan(&self, route: RouteHandle) -> BoxFuture<'_, Result<ReadLoan<'_>, UStatus>> {
        Box::pin(async move {
            match self.try_receive_loan(route)? {
                RxLoanPoll::Frame(loan) => Ok(loan),
                RxLoanPoll::Empty => Err(nothing_queued()),
                RxLoanPoll::WorkLimit => Err(UCode::ResourceExhausted.into()),
            }
        })
    }

    fn try_receive_loan(&self, route: RouteHandle) -> Result<RxLoanPoll<'_>, UStatus> {
        let _setup = self.loan_setup(route)?;
        match self.pool.receive(self.origin, route)? {
            Some((token, attributes, payload_len)) => {
                let loan = spi::read_loan(self, token, attributes, payload_len)?;
                self.fresh(loan.attributes())?;
                Ok(RxLoanPoll::Frame(loan))
            }
            None => Ok(RxLoanPoll::Empty),
        }
    }

    fn service(&self, work_limit: u32) -> Result<ServiceReport, UStatus> {
        let limit = usize::try_from(work_limit).unwrap_or(usize::MAX);
        let reclaimed = self.pool.service_returns(limit);
        let completed = u32::try_from(reclaimed).unwrap_or(u32::MAX);
        Ok(ServiceReport {
            completed,
            faulted: 0,
            more_work: self.pool.pending_returns() > 0,
        })
    }

    fn validate_binding(&self, binding: &crate::RouteBinding) -> Result<(), UStatus> {
        let (actual, matches_identity) = self.lookup_loan_route(binding.handle(), |entry| {
            (
                entry.setup,
                entry.identity.as_deref() == Some(binding.identity()),
            )
        })?;
        let requested = binding.setup();
        let direction_ok = (!requested.direction().allows_send()
            || actual.direction().allows_send())
            && (!requested.direction().allows_receive() || actual.direction().allows_receive());
        if !matches_identity
            || !direction_ok
            || actual.path() != requested.path()
            || actual.align() < requested.align()
            || actual.max_payload_len() != requested.max_payload_len()
            || actual.max_metadata_len() != requested.max_metadata_len()
            || actual.sizing() != requested.sizing()
        {
            return refuse(
                UCode::InvalidArgument,
                "route binding does not match prepared route setup",
            );
        }
        Ok(())
    }
}

// Reclaim provisional custody even if an injected clock or byte owner unwinds.
struct Rollback<F: FnOnce()>(Option<F>);
impl<F: FnOnce()> Drop for Rollback<F> {
    fn drop(&mut self) {
        if let Some(abort) = self.0.take() {
            abort();
        }
    }
}
impl InMemoryTransport {
    fn commit_slot_now(
        &self,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'static>, CommitError> {
        let header = self
            .pool
            .writing_header(self.origin, &token)
            .map_err(CommitError::not_exposed)?;
        let mut rollback = Rollback(Some(|| {
            let _ = self.pool.release(self.origin, &token, true);
        }));
        self.fresh(&header).map_err(CommitError::not_exposed)?;
        rollback.0 = None;
        self.pool
            .commit(self.origin, &token, written)
            .map(|()| CommitReceipt::Ready)
            .map_err(CommitError::not_exposed)
    }
}

impl InMemoryTransport {
    fn commit_reserved_now(
        &self,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'static>, OwnedSendError> {
        // Check ownership before invoking a byte owner or sampling the clock.
        // Keep the reservation charged until validation completes.
        if !lock(&self.owned).reservations.contains_key(&ticket.key()) {
            let status = UStatus::fail(
                UCode::FailedPrecondition,
                "unknown or consumed reservation ticket",
            );
            return Err(OwnedSendError::not_exposed(status, frame));
        }
        let mut rollback = Rollback(Some(|| {
            lock(&self.owned).release_ticket(ticket.key());
        }));
        let valid = frame
            .try_payload_len()
            .and_then(|_| self.fresh(frame.attributes()));
        let mut owned = lock(&self.owned);
        let index = owned.release_ticket(ticket.key());
        rollback.0 = None;
        if let Err(e) = valid {
            return Err(OwnedSendError::not_exposed(e, frame));
        }
        let Some(route) = index.and_then(|index| owned.routes.get_mut(index)) else {
            drop(owned);
            let status = UStatus::fail(
                UCode::FailedPrecondition,
                "unknown or consumed reservation ticket",
            );
            return Err(OwnedSendError::not_exposed(status, frame));
        };
        let addresses = route.config.addresses();
        if !addresses.accepts(&self.authority, frame.attributes()) {
            drop(owned);
            let status = UStatus::fail(
                UCode::InvalidArgument,
                "the frame's addresses are not those of the route",
            );
            return Err(OwnedSendError::not_exposed(status, frame));
        }
        route.frames.push_back(frame);
        Ok(CommitReceipt::Ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_origin_stops_at_u32_max_and_never_wraps_below_first_origin() {
        let counter = AtomicU32::new(u32::MAX - 1);
        assert_eq!(issue_origin(&counter), Ok(TransportOrigin(u32::MAX - 1)));
        assert_eq!(issue_origin(&counter), Ok(TransportOrigin(u32::MAX)));
        let exhausted = issue_origin(&counter);
        assert_eq!(
            exhausted.err().and_then(|s| s.canonical_code()),
            Some(UCode::ResourceExhausted)
        );
        assert_eq!(counter.load(Ordering::Relaxed), 0);
        // Never enters 0..FIRST_ORIGIN.
        assert_eq!(
            issue_origin(&counter)
                .err()
                .and_then(|s| s.canonical_code()),
            Some(UCode::ResourceExhausted)
        );
    }

    #[test]
    fn classic_listener_id_issues_u64_max_then_exhausts() {
        let next = spi::CounterU64::new(u64::MAX);
        assert_eq!(next.issue_nonzero(), Ok(u64::MAX));
        let err = next.issue_nonzero();
        assert_eq!(
            err.err().and_then(|s| s.canonical_code()),
            Some(UCode::ResourceExhausted)
        );
    }
}
