// SPDX-License-Identifier: Apache-2.0
//! Listener callbacks that survive the futures that run them, with keyed waiter cleanup and an
//! iterative stack-bounded driver.
//!
//! Each registration has a [`Mailbox`]. A sender puts a message into every mailbox that wants it in one
//! pre-allocated step, and then helps to run the callbacks. The callback future belongs to the mailbox
//! and not to the sender, so a sender that is dropped half way loses nothing: the next one that waits
//! on the mailbox, [`InMemoryTransport::deliver_pending`](crate::InMemoryTransport::deliver_pending),
//! or an owner polling [`InMemoryTransport::service_once`](crate::InMemoryTransport::service_once) goes
//! on where it stopped.
//!
//! A callback may call back into the transport. Callbacks are NEVER polled recursively while another
//! callback is active on the current thread (`LEVELS` has depth at most 1): any work emitted from
//! inside a callback is handed to the outer iterative [`Deliver`] driver.

use super::waiter::drop_isolated;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::mem;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Wake, Waker};

use up_core::UCode;

use crate::{ListenerId, LocalAuthority, MessageFilter, platform::WallClock};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::{fmt, future::poll_fn};
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
use crate::message::UMessage;
use crate::status::UStatus;
use crate::transport::spi::{CounterU64, issue_nonzero_u64};
use crate::transport::{BoxFuture, UListener};

/// Maximum flat driver steps executed in a single [`Deliver::poll`] before yielding to the executor.
const MAX_POLL_STEPS: usize = 64;

/// Shared counters for classic mailbox drops and TTL expirations.
#[derive(Default)]
pub(crate) struct MetricsCounters {
    faults: CounterU64<crate::transport::spi::Metric>,
    invalid: CounterU64<crate::transport::spi::Metric>,
    expired_messages: CounterU64<crate::transport::spi::Metric>,
    closed_dropped_messages: CounterU64<crate::transport::spi::Metric>,
}

impl MetricsCounters {
    pub(super) fn add_expired(&self, count: u64) {
        self.expired_messages.saturating_add(count);
    }

    pub(super) fn add_closed_dropped(&self, count: u64) {
        self.closed_dropped_messages.saturating_add(count);
    }

    pub(crate) fn fresh(
        &self,
        header: &crate::UAttributes,
        wall: &dyn WallClock,
    ) -> Result<(), UStatus> {
        if header.ttl() == 0 {
            return Ok(());
        }
        let Some(now) = wall.now_ms() else {
            self.faults.saturating_add(1);
            return Err(UCode::FailedPrecondition.into());
        };
        if header.is_expired_at(now) {
            self.add_expired(1);
            return Err(UCode::DeadlineExceeded.into());
        }
        Ok(())
    }
    pub(crate) fn snapshot(&self) -> (u64, u64, u64, u64) {
        (
            self.expired_messages.load(),
            self.closed_dropped_messages.load(),
            self.faults.load(),
            self.invalid.load(),
        )
    }
}

use crate::transport::spi::{WaiterGuard, WaiterSlab as Waiters};

// Construct a boxed callback only if the synchronous listener declines the message.
// Both paths execute outside the mailbox lock, inside the same reentrancy frame.
enum Step {
    Start(UMessage),
    Resume(ParkedCallback),
}

// A drain may be cancelled while a nested send is its only source of progress.
// Remember unfinished deliveries by weak reference so a new driver can resume
// them without creating ownership cycles between listeners.
struct ParkedCallback {
    future: BoxFuture<'static, ()>,
    deliveries: Vec<(Weak<Mailbox>, u64, u64)>,
}

/// The callback of the oldest message.
#[derive(Default)]
enum Callback {
    #[default]
    None,
    /// Started, and waiting for a wake-up.
    Parked(ParkedCallback),
    /// Being polled at this moment.
    Polling,
}

#[derive(Default)]
struct State {
    queue: VecDeque<UMessage>,
    callback: Callback,
    /// Messages that were ever put in. The number of a message is this count before it.
    accepted: u64,
    /// Messages whose callback has completed or expired. While a callback runs, this is its number.
    completed: u64,
    /// No further message is taken in and no further callback starts.
    closed: bool,
}

impl State {
    fn is_running(&self) -> bool {
        !matches!(self.callback, Callback::None)
    }

    /// Whether every message in the inclusive range `first..=last` needs no more waiting:
    /// all callbacks completed, or never start.
    fn is_range_settled(&self, first: u64, last: u64) -> bool {
        last < self.completed
            || (self.closed
                && !(self.is_running() && self.completed >= first && self.completed <= last))
    }
}

/// Next mailbox key. `0` is the exhaustion sentinel after issuing `u64::MAX`.
static NEXT_MAILBOX: CounterU64 = CounterU64::new(1);

/// The messages of one registration, in order, and the callback that is running.
pub struct ListenerMailbox {
    control: Arc<Control>,
    wall: Arc<dyn WallClock>,
    retired: AtomicBool,
    key: u64,
    listener: Mutex<Option<Arc<dyn UListener>>>,
    capacity: usize,
    state: Mutex<State>,
    waiters: Arc<Waiters>,
    contenders: Arc<Waiters>,
    metrics: Arc<MetricsCounters>,
}

type Mailbox = ListenerMailbox;
impl ListenerMailbox {
    fn try_new(
        listener: Arc<dyn UListener>,
        capacity: usize,
        owner: &Arc<ServiceOwner>,
    ) -> Result<Arc<Self>, UStatus> {
        let mut queue = VecDeque::new();
        queue.try_reserve_exact(capacity).map_err(|_| {
            UStatus::fail(
                UCode::ResourceExhausted,
                "cannot pre-allocate listener mailbox",
            )
        })?;
        let key = issue_nonzero_u64(&NEXT_MAILBOX)?;
        Ok(Arc::new(Mailbox {
            key,
            listener: Mutex::new(Some(listener)),
            capacity,
            control: Arc::new(Control {
                owner: Arc::downgrade(owner),
                key,
                state: AtomicUsize::new(0),
                done: AtomicBool::new(false),
                ack: AtomicBool::new(false),
            }),
            wall: owner.wall.clone(),
            retired: AtomicBool::new(false),
            state: Mutex::new(State {
                queue,
                callback: Callback::None,
                accepted: 0,
                completed: 0,
                closed: false,
            }),
            waiters: Waiters::with_parent(owner.waiters.clone())?,
            contenders: Waiters::try_new(owner.wait_limit)?,
            metrics: owner.metrics.clone(),
        }))
    }

    pub(super) fn is_for(&self, listener: &Arc<dyn UListener>) -> bool {
        lock(&self.listener)
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, listener))
    }

    pub(super) fn is_full(&self) -> bool {
        let state = lock(&self.state);
        state.queue.len() >= self.capacity || state.accepted == u64::MAX
    }

    pub(super) fn is_running(&self) -> bool {
        lock(&self.state).is_running()
    }

    pub(super) fn active_waiter_count(&self) -> usize {
        self.waiters
            .active_count()
            .saturating_add(self.contenders.active_count())
    }

    /// Puts a message into the pre-allocated queue and returns what to wait for.
    pub(super) fn put(self: &Arc<Self>, message: UMessage) -> Delivery {
        let mut state = lock(&self.state);
        let number = state.accepted;
        state.accepted = number.saturating_add(1);
        state.queue.push_back(message);
        Delivery {
            mailbox: Arc::clone(self),
            first: number,
            last: number,
        }
    }

    /// The delivery to drive for this mailbox, if any callback is still running or queued.
    ///
    /// For a closed mailbox, always returns the exact running callback ordinal (`state.completed`)
    /// so discarded queued tail messages never mask an in-flight callback.
    pub(super) fn pending_delivery(self: &Arc<Self>) -> Option<Delivery> {
        let state = lock(&self.state);
        if state.closed {
            state.is_running().then(|| Delivery {
                mailbox: Arc::clone(self),
                first: state.completed,
                last: state.completed,
            })
        } else {
            let last = state.accepted.checked_sub(1)?;
            let first = state.completed;
            (!state.is_range_settled(first, last)).then(|| Delivery {
                mailbox: Arc::clone(self),
                first,
                last,
            })
        }
    }

    /// Drops queued messages whose callbacks have not started, records the dropped count, and starts
    /// no further callbacks.
    pub(super) fn close(&self) {
        self.control.close();
        let dropped = {
            // Serialize queue removal with the whole publication turn. The close bit
            // itself is lock-free, including when released in a callback destructor.
            let owner = self.control.owner.upgrade();
            let _publication = owner.as_ref().map(|o| lock(&o.registry));
            let mut state = lock(&self.state);
            if state.closed {
                return;
            }
            state.closed = true;
            mem::take(&mut state.queue)
        };
        let count = u64::try_from(dropped.len()).unwrap_or(u64::MAX);
        self.metrics.add_closed_dropped(count);
        // Completion includes payload destruction, even during unwinding.
        struct Closing<'a>(&'a Mailbox);
        impl Drop for Closing<'_> {
            fn drop(&mut self) {
                self.0.retired.store(true, Ordering::Release);
                self.0.waiters.wake_all();
            }
        }
        let _closing = Closing(self);
        drop(dropped);
    }

    /// Executes at most one callback poll step toward `done`, never recursing while another
    /// callback is active on this thread.
    fn poll_step(
        &self,
        done: impl Fn(&State) -> bool,
        context: &mut Context<'_>,
        mut waiter: Option<&mut WaiterGuard>,
        contender: &mut WaiterGuard,
        nested: &mut Vec<WorkItem>,
    ) -> Poll<Result<(), UStatus>> {
        debug_assert!(
            !Frame::is_active(),
            "Mailbox::poll_step must never run recursively inside an active callback frame"
        );
        // Register before inspecting state so no wake between check and park is missed.
        // A single owner tick never parks and therefore needs no observer.
        let observe = waiter.is_some();
        if let Some(observer) = waiter.as_deref_mut() {
            observer.arm(context.waker())?;
        }
        let step = {
            let owner = self.control.owner.upgrade();
            let publication = owner.as_ref().map(|o| lock(&o.registry));
            let mut state = lock(&self.state);
            drop(publication);
            if done(&state) {
                return Poll::Ready(Ok(()));
            }
            match mem::replace(&mut state.callback, Callback::Polling) {
                Callback::Parked(callback) => Step::Resume(callback),
                Callback::Polling => {
                    drop(state);
                    if observe {
                        contender.arm(context.waker())?;
                        if !matches!(lock(&self.state).callback, Callback::Polling) {
                            context.waker().wake_by_ref();
                        }
                    }
                    return Poll::Pending;
                }
                Callback::None => {
                    if state.closed || self.control.closed() {
                        state.callback = Callback::None;
                        drop(state);
                        if let Some(observer) = waiter {
                            observer.cancel();
                        }
                        self.close();
                        return Poll::Ready(Ok(()));
                    }
                    let Some(message) = state.queue.pop_front() else {
                        state.callback = Callback::None;
                        return Poll::Ready(Ok(()));
                    };
                    Step::Start(message)
                }
            }
        };
        let running = Running(self);
        let waker = Waker::from(Arc::clone(&self.waiters));
        let frame = Frame::enter(self.key);
        let mut dependencies = Vec::new();
        let mut callback: Option<BoxFuture<'static, ()>> = match step {
            Step::Resume(parked) => {
                dependencies = parked.deliveries;
                Some(parked.future)
            }
            Step::Start(message) => {
                let valid = message
                    .try_payload()
                    .inspect_err(|_| self.metrics.invalid.saturating_add(1))
                    .and_then(|_| self.metrics.fresh(message.attributes(), &*self.wall));
                if valid.is_err() || !self.control.start() {
                    if valid.is_ok() {
                        self.metrics.add_closed_dropped(1);
                    }
                    drop(message);
                    None
                } else {
                    let listener = lock(&self.listener).clone();
                    listener.and_then(|listener| match listener.try_on_receive(message) {
                        Ok(()) => None,
                        Err(message) => {
                            Some(Box::pin(async move { listener.on_receive(message).await })
                                as BoxFuture<'static, ()>)
                        }
                    })
                }
            }
        };
        let pending = callback.as_mut().is_some_and(|f| {
            f.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        });
        if pending && let Some(parked) = callback.take() {
            nested.append(&mut frame.leave());
            for (weak, first, last) in dependencies.drain(..) {
                if let Some(mailbox) = weak.upgrade()
                    && !lock(&mailbox.state).is_range_settled(first, last)
                {
                    nested.push(WorkItem::Delivery(Delivery {
                        mailbox,
                        first,
                        last,
                    }));
                }
            }
            for item in nested.iter() {
                if let WorkItem::Delivery(Delivery {
                    mailbox,
                    first,
                    last,
                }) = item
                    && self.key != mailbox.key
                {
                    let weak = Arc::downgrade(mailbox);
                    if let Some((_, cur_first, cur_last)) =
                        dependencies.iter_mut().find(|(m, _, _)| m.ptr_eq(&weak))
                    {
                        *cur_first = (*cur_first).min(*first);
                        *cur_last = (*cur_last).max(*last);
                    } else {
                        dependencies.push((weak, *first, *last));
                    }
                }
            }
            running.park(ParkedCallback {
                future: parked,
                deliveries: dependencies,
            });
            return Poll::Pending;
        }
        // A successful drain includes all user future destructors. Keep the frame
        // active while they run so reentrant work also follows the bounded driver.
        drop(callback);
        nested.append(&mut frame.leave());
        drop(running);
        let finished = done(&lock(&self.state));
        if finished {
            Poll::Ready(Ok(()))
        } else {
            // More queued messages remain for this delivery; caller continues in the flat loop.
            Poll::Pending
        }
    }
}

/// A callback that was taken out of its mailbox. Dropping it marks the callback done, also when it
/// panicked.
struct Running<'m>(&'m Mailbox);

impl Running<'_> {
    /// Puts the callback back and wakes any thread waiting on `Polling`.
    fn park(self, callback: ParkedCallback) {
        {
            let mut state = lock(&self.0.state);
            state.callback = Callback::Parked(callback);
        }
        let mailbox = self.0;
        mem::forget(self);
        mailbox.contenders.wake_all();
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.0.state);
            state.callback = Callback::None;
            self.0.control.state.fetch_and(!RUNNING, Ordering::AcqRel);
            state.completed = state.completed.saturating_add(1);
        }
        self.0.contenders.wake_all();
        self.0.waiters.wake_all();
    }
}

/// One unit of work driven iteratively by [`Deliver`].
pub(super) enum WorkItem {
    Delivery(Delivery),
    Drain(Arc<Mailbox>),
}

impl WorkItem {
    fn mailbox(&self) -> &Arc<Mailbox> {
        match self {
            WorkItem::Delivery(delivery) => &delivery.mailbox,
            WorkItem::Drain(mailbox) => mailbox,
        }
    }

    fn try_coalesce(&mut self, incoming: &Self) -> bool {
        match (self, incoming) {
            (Self::Drain(a), Self::Drain(b)) => a.key == b.key,
            (Self::Delivery(a), Self::Delivery(b)) if a.mailbox.key == b.mailbox.key => {
                a.first = a.first.min(b.first);
                a.last = a.last.max(b.last);
                true
            }
            _ => false,
        }
    }

    fn is_done(&self, state: &State) -> bool {
        match self {
            WorkItem::Delivery(delivery) => state.is_range_settled(delivery.first, delivery.last),
            WorkItem::Drain(_) => !state.is_running(),
        }
    }
}

struct Level {
    mailbox: u64,
    nested: Vec<WorkItem>,
}

thread_local! {
    /// The callback currently being polled on this thread (depth at most 1).
    #[expect(
        clippy::disallowed_types,
        reason = "reentrancy-only RAII trampoline stack, empty at top-level poll boundaries"
    )]
    static LEVELS: RefCell<Vec<Level>> = const { RefCell::new(Vec::new()) };
}

/// Synchronous trampoline for reentrant polls and legacy self-unregistration.
/// Revocation and the quiescence condition both live in shared mailbox state.
/// No callback identity is carried across suspension or required of a helper.
pub(super) struct Frame;

impl Frame {
    fn enter(mailbox: u64) -> Self {
        LEVELS.with_borrow_mut(|levels| {
            levels.push(Level {
                mailbox,
                nested: Vec::new(),
            });
        });
        Frame
    }

    /// Ends the level and returns the work items handed to it.
    fn leave(self) -> Vec<WorkItem> {
        mem::forget(self);
        LEVELS
            .with_borrow_mut(Vec::pop)
            .map(|level| level.nested)
            .unwrap_or_default()
    }

    /// True iff a callback is currently executing on this thread.
    pub(super) fn is_active() -> bool {
        LEVELS.with_borrow(|levels| !levels.is_empty())
    }

    /// The mailbox key of the innermost callback currently executing on this thread.
    ///
    /// Checks ONLY the innermost active callback (true self-removal), never ancestors.
    pub(super) fn current_mailbox() -> Option<u64> {
        LEVELS.with_borrow(|levels| levels.last().map(|level| level.mailbox))
    }

    fn hand_over_all(items: Vec<WorkItem>) -> bool {
        LEVELS.with_borrow_mut(|levels| match levels.last_mut() {
            Some(level) => {
                level.nested.extend(items);
                true
            }
            None => false,
        })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // A callback panicked. What it sent stays in the mailboxes for the next waiter.
        let level = LEVELS.with_borrow_mut(Vec::pop);
        drop(level);
    }
}

/// Inclusive range of messages (`first..=last`) in one mailbox.
pub(super) struct Delivery {
    mailbox: Arc<Mailbox>,
    first: u64,
    last: u64,
}

// A wake from a parked callback can coalesce with the quota wake for
// unvisited work. Remember it through the end of that pass. A single relay
// also lets the executor move the driver between tasks without rearming
// hundreds of parked waiters on every poll.
#[derive(Default)]
struct DriverWake {
    task: Mutex<Option<Waker>>,
    notified: AtomicBool,
}
impl DriverWake {
    fn notify(&self) {
        self.notified.store(true, Ordering::Release);
        let task = lock(&self.task).clone();
        if let Some(task) = task {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || task.wake()));
        }
    }
}

struct EntryWake {
    driver: Arc<DriverWake>,
    ready: AtomicBool,
}
impl Wake for EntryWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.ready.store(true, Ordering::Release);
        self.driver.notify();
    }
}

struct WorkEntry {
    item: WorkItem,
    waiter: WaiterGuard,
    contender: WaiterGuard,
    wake: Arc<EntryWake>,
    dep_mailboxes: Vec<u64>,
}

impl WorkEntry {
    fn new(item: WorkItem, driver: &Arc<DriverWake>) -> Self {
        let waiter = WaiterGuard::new(Arc::clone(&item.mailbox().waiters));
        let contender = WaiterGuard::new(Arc::clone(&item.mailbox().contenders));
        let wake = Arc::new(EntryWake {
            driver: Arc::clone(driver),
            ready: AtomicBool::new(false),
        });
        WorkEntry {
            item,
            waiter,
            contender,
            wake,
            dep_mailboxes: Vec::new(),
        }
    }
}

/// Iterative flat driver for deliveries and peer drains.
/// A full waiter table refuses observation with ResourceExhausted. The owner
/// still holds the accepted delivery. Do not replay it.
///
/// Runs callbacks at stack depth 1 with bounded step quota per poll, handing work to the enclosing
/// callback when polled re-entrantly, and retiring all waiter registrations automatically on drop.
#[must_use = "futures do nothing unless polled"]
pub struct ListenerDelivery {
    entries: VecDeque<WorkEntry>,
    parked: VecDeque<WorkEntry>,
    signal: Arc<DriverWake>,
    mode: DriverMode,
}

enum DriverMode {
    // Caller-visible sends and drains must surface observation errors.
    Caller,
    // An occupied slot already has an observer. Continue to the next ordinal.
    // Keep the result across quota yields so a skipped tail cannot hide earlier work.
    Sweep { observed: bool },
    // The periodic owner poll never parks.
    Tick,
}

type Deliver = ListenerDelivery;
impl ListenerDelivery {
    pub(super) fn from_deliveries(deliveries: Vec<Delivery>) -> Self {
        Self::new(deliveries.into_iter().map(WorkItem::Delivery))
    }

    fn clear_observers(&mut self) {
        let task = lock(&self.signal.task).take();
        self.entries.clear();
        self.parked.clear();
        drop_isolated(task);
    }

    fn new(items: impl IntoIterator<Item = WorkItem>) -> Self {
        let signal: Arc<DriverWake> = Arc::default();
        let entries = items
            .into_iter()
            .map(|item| WorkEntry::new(item, &signal))
            .collect();
        Deliver {
            entries,
            parked: VecDeque::new(),
            signal,
            mode: DriverMode::Caller,
        }
    }
}

impl Future for Deliver {
    type Output = Result<(), UStatus>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        if Frame::is_active() {
            let this = &mut *self;
            let items: Vec<WorkItem> = this
                .entries
                .drain(..)
                .chain(this.parked.drain(..))
                .map(|entry| entry.item)
                .collect();
            let task = lock(&this.signal.task).take();
            let _ = Frame::hand_over_all(items);
            drop_isolated(task);
            return Poll::Ready(Ok(()));
        }

        let this = &mut *self;
        let old = lock(&this.signal.task).replace(context.waker().clone());
        drop_isolated(old);
        let interrupted = if this.entries.is_empty() {
            // The preceding pass finished. Wake only parked entries whose observer signaled.
            this.signal.notified.store(false, Ordering::Release);
            let mut remaining = VecDeque::with_capacity(this.parked.len());
            while let Some(entry) = this.parked.pop_front() {
                if entry.wake.ready.swap(false, Ordering::AcqRel) {
                    this.entries.push_back(entry);
                } else {
                    remaining.push_back(entry);
                }
            }
            this.parked = remaining;
            false
        } else {
            // A signal after this load directly wakes the current task.
            this.signal.notified.load(Ordering::Acquire)
        };
        let mut steps = 0usize;

        while let Some(mut entry) = this.entries.pop_front() {
            if steps >= MAX_POLL_STEPS {
                this.entries.push_front(entry);
                context.waker().wake_by_ref();
                return Poll::Pending;
            }
            steps = steps.saturating_add(1);

            let mut nested = Vec::new();
            let mailbox = Arc::clone(entry.item.mailbox());
            entry.wake.ready.store(false, Ordering::Release);
            let entry_signal = Waker::from(Arc::clone(&entry.wake));
            let polled = match mailbox.poll_step(
                |state| entry.item.is_done(state),
                &mut Context::from_waker(&entry_signal),
                (!matches!(this.mode, DriverMode::Tick)).then_some(&mut entry.waiter),
                &mut entry.contender,
                &mut nested,
            ) {
                Poll::Ready(Err(e))
                    if matches!(this.mode, DriverMode::Sweep { .. })
                        && e.canonical_code() == Some(UCode::ResourceExhausted) =>
                {
                    continue;
                }
                Poll::Ready(Err(e)) => {
                    this.clear_observers();
                    return Poll::Ready(Err(e));
                }
                result => result?,
            };
            if let DriverMode::Sweep { observed } = &mut this.mode {
                *observed = true;
            }
            let mut active = if polled.is_pending() {
                Some(entry)
            } else {
                drop(entry);
                None
            };
            for item in nested {
                if let Some(entry) = active.as_mut()
                    && let WorkItem::Delivery(dep) = &item
                    && dep.mailbox.key != mailbox.key
                    && !entry.dep_mailboxes.contains(&dep.mailbox.key)
                {
                    entry.dep_mailboxes.push(dep.mailbox.key);
                }
                if active.as_mut().is_some_and(|e| e.item.try_coalesce(&item))
                    || this
                        .entries
                        .iter_mut()
                        .any(|e: &mut WorkEntry| e.item.try_coalesce(&item))
                {
                    continue;
                }
                if this.parked.iter_mut().any(|e: &mut WorkEntry| {
                    if e.item.try_coalesce(&item) {
                        e.wake.ready.store(true, Ordering::Release);
                        true
                    } else {
                        false
                    }
                }) {
                    this.signal.notified.store(true, Ordering::Release);
                    continue;
                }
                this.entries.push_back(WorkEntry::new(item, &this.signal));
            }
            let mut progressed = active.is_none();
            if let Some(entry) = active {
                // If the callback finished one message of a multi-message delivery (still runnable),
                // keep it in the ready queue; if it genuinely parked, move it to `parked`.
                let still_runnable = {
                    let state = lock(&mailbox.state);
                    !entry.item.is_done(&state) && !state.is_running() && !state.queue.is_empty()
                };
                if still_runnable {
                    progressed = true;
                    this.entries.push_back(entry);
                } else {
                    this.parked.push_back(entry);
                }
            }
            if progressed {
                for parked in &mut this.parked {
                    if parked.dep_mailboxes.contains(&mailbox.key) {
                        parked.wake.ready.store(true, Ordering::Release);
                        this.signal.notified.store(true, Ordering::Release);
                    }
                }
            }
        }

        if this.parked.is_empty() {
            Poll::Ready(Ok(()))
        } else {
            if interrupted || this.signal.notified.load(Ordering::Acquire) {
                context.waker().wake_by_ref();
            }
            Poll::Pending
        }
    }
}

/// Use the same bounded driver for a drain as for ordinary delivery. A target
/// can await a reply sent by a nested callback, even on a single-thread executor.
/// Once the target is quiet, unrelated pending work remains in its own mailbox.
#[must_use = "futures do nothing unless polled"]
pub(super) struct DrainUntilQuiet {
    target: Arc<Mailbox>,
    work: Deliver,
}

impl DrainUntilQuiet {
    pub(super) fn new(target: Arc<Mailbox>) -> Self {
        Self {
            work: Deliver::new([WorkItem::Drain(Arc::clone(&target))]),
            target,
        }
    }
}

impl Future for DrainUntilQuiet {
    type Output = Result<(), UStatus>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        // A join begun outside a callback has no peer edge. It cannot hand
        // its observer to a callback and still promise to wake its caller.
        if Frame::is_active() {
            self.work.clear_observers();
            return Poll::Ready(Err(UCode::Aborted.into()));
        }
        if self.target.is_running() {
            let _ = Pin::new(&mut self.work).poll(context)?;
        }
        if self.target.is_running() {
            Poll::Pending
        } else {
            Poll::Ready(Ok(()))
        }
    }
}

const CLOSED: usize = 1usize << (usize::BITS - 1);
const RUNNING: usize = CLOSED >> 1;
const COUNT: usize = RUNNING - 1;
struct Control {
    owner: Weak<ServiceOwner>,
    key: u64,
    state: AtomicUsize,
    done: AtomicBool,
    ack: AtomicBool,
}
impl Control {
    fn update(&self, change: impl Fn(usize) -> Option<usize>) -> Result<usize, usize> {
        let mut current = self.state.load(Ordering::Acquire);
        loop {
            let next = change(current).ok_or(current)?;
            match self.state.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(old) => return Ok(old),
                Err(observed) => current = observed,
            }
        }
    }
    fn closed(&self) -> bool {
        self.state.load(Ordering::Acquire) & CLOSED != 0
    }
    fn close(&self) {
        self.state.fetch_or(CLOSED, Ordering::AcqRel);
    }
    fn start(&self) -> bool {
        self.update(|s| (s & (CLOSED | RUNNING) == 0).then_some(s | RUNNING))
            .is_ok()
    }
    fn acquire(self: &Arc<Self>) -> Result<ListenerGuard, UStatus> {
        self.update(|s| {
            if s & CLOSED != 0 || s & COUNT == COUNT {
                None
            } else {
                s.checked_add(1)
            }
        })
        .map_err(|s| {
            if s & CLOSED != 0 {
                UCode::FailedPrecondition
            } else {
                UCode::ResourceExhausted
            }
        })?;
        Ok(ListenerGuard {
            control: self.clone(),
        })
    }
}
/// Move-only authority over a single registration generation.
/// Last release fences admission. It never waits or runs a callback.
/// ```compile_fail
/// fn duplicate(g:up_rust::ListenerGuard){let _=g.clone();}
/// ```
#[must_use = "retain the guard for the subscription lifetime"]
pub struct ListenerGuard {
    control: Arc<Control>,
}
impl fmt::Debug for ListenerGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ListenerGuard(..)")
    }
}
impl PartialEq for ListenerGuard {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.control, &other.control)
    }
}
impl Eq for ListenerGuard {}
impl Drop for ListenerGuard {
    fn drop(&mut self) {
        let _ = self.control.update(|s| {
            let count = s & COUNT;
            if count == 0 {
                return None;
            }
            Some(s.saturating_sub(1) | if count == 1 { CLOSED } else { 0 })
        });
    }
}
impl ListenerGuard {
    /// Diagnostic identifier. This value conveys no teardown authority.
    #[must_use]
    pub fn id(&self) -> ListenerId {
        ListenerId(self.control.key)
    }
    /// Close this generation for every guard without joining a callback.
    pub fn revoke(&self) {
        self.control.close();
    }
    /// Close and join from an independent task. Cancellation permits retry.
    /// A separate physical return barrier is required for external memory.
    ///
    /// # Errors
    /// Callback waits are aborted. Owner loss without completion is a fault.
    pub async fn drain(&self) -> Result<(), UStatus> {
        self.revoke();
        if Frame::is_active() {
            return Err(UCode::Aborted.into());
        }
        self.join().await
    }
    async fn join(&self) -> Result<(), UStatus> {
        if self.control.done.load(Ordering::Acquire) {
            return Ok(());
        }
        let owner = self
            .control
            .owner
            .upgrade()
            .ok_or(UCode::FailedPrecondition)?;
        owner.join(&self.control).await
    }
    /// Close and claim the one removal acknowledgement. Only exact self-removal
    /// can return before completion. It is never a reclamation barrier.
    ///
    /// # Errors
    /// NotFound after acknowledgement, Aborted on a cycle or foreign callback.
    pub async fn unregister(&self) -> Result<(), UStatus> {
        if self.control.ack.load(Ordering::Acquire) {
            return Err(UCode::NotFound.into());
        }
        self.join().await?;
        if self.control.ack.swap(true, Ordering::AcqRel) {
            return Err(UCode::NotFound.into());
        }
        Ok(())
    }
}
struct Registration {
    listener_addr: usize,
    filter: MessageFilter,
    mailbox: Arc<Mailbox>,
}
struct PullEntry {
    seq: u64,
    message: UMessage,
}

#[derive(Default)]
struct Registry {
    listeners: VecDeque<Registration>,
    listener_addrs: BTreeMap<usize, usize>,
    cursor: usize,
    pull: VecDeque<PullEntry>,
    pull_seq: u64,
}
/// A bounded listener registry and independent progress source for one endpoint.
/// Keep an owner alive and service it periodically, even without client traffic.
pub struct ServiceOwner {
    registry: Mutex<Registry>,
    limit: usize,
    depth: usize,
    wait_limit: usize,
    waiters: Arc<Waiters>,
    pub(crate) metrics: Arc<MetricsCounters>,
    pub(crate) wall: Arc<dyn WallClock>,
}
impl fmt::Debug for ServiceOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceOwner")
            .field("depth", &self.depth)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}
impl Drop for ServiceOwner {
    fn drop(&mut self) {
        let state = self
            .registry
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for entry in &state.listeners {
            entry.mailbox.control.close();
        }
    }
}
impl ServiceOwner {
    /// Create an endpoint with independent message, registration and waiter limits.
    /// # Errors
    /// Allocation failed or waiter capacity was zero.
    pub fn try_new(depth: usize, limit: usize, wait_limit: usize) -> Result<Arc<Self>, UStatus> {
        Self::with_clock(
            depth,
            limit,
            wait_limit,
            Arc::new(crate::platform::SystemWallClock),
        )
    }
    /// Create an endpoint with an injected wall clock.
    /// # Errors
    /// Allocation failed or waiter capacity was zero.
    pub fn with_clock(
        depth: usize,
        limit: usize,
        wait_limit: usize,
        wall: Arc<dyn WallClock>,
    ) -> Result<Arc<Self>, UStatus> {
        if wait_limit == 0 {
            return Err(UCode::InvalidArgument.into());
        }
        let mut registry = Registry::default();
        registry
            .pull
            .try_reserve_exact(depth)
            .map_err(|_| UCode::ResourceExhausted)?;
        registry
            .listeners
            .try_reserve_exact(limit)
            .map_err(|_| UCode::ResourceExhausted)?;
        Ok(Arc::new(Self {
            registry: Mutex::new(registry),
            limit,
            depth,
            wait_limit,
            wall,
            waiters: Waiters::try_new(wait_limit)?,
            metrics: Arc::default(),
        }))
    }
    /// Register or acquire another guard for the same listener and equivalent filter.
    /// # Errors
    /// Allocation, identity or registration capacity exhausted.
    pub fn attach(
        self: &Arc<Self>,
        authority: &LocalAuthority,
        filter: MessageFilter,
        listener: Arc<dyn UListener>,
    ) -> Result<(Arc<ListenerMailbox>, ListenerGuard), UStatus> {
        let listener_addr = Arc::as_ptr(&listener).cast::<()>().addr();
        let candidate = Mailbox::try_new(listener.clone(), self.depth, self)?;
        let mut reg = lock(&self.registry);
        if reg.listener_addrs.contains_key(&listener_addr) {
            for entry in &reg.listeners {
                if entry.listener_addr == listener_addr
                    && !entry.mailbox.control.closed()
                    && entry.mailbox.is_for(&listener)
                    && entry.filter.resolved_eq(&filter, authority)
                {
                    match entry.mailbox.try_guard() {
                        Ok(guard) => return Ok((entry.mailbox.clone(), guard)),
                        Err(e) if e.canonical_code() == Some(UCode::FailedPrecondition) => continue,
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        if reg.listeners.len() >= self.limit {
            return Err(UCode::ResourceExhausted.into());
        }
        let guard = candidate.try_guard()?;
        reg.listeners.push_back(Registration {
            listener_addr,
            filter,
            mailbox: candidate.clone(),
        });
        let count = reg.listener_addrs.entry(listener_addr).or_insert(0);
        *count = count.saturating_add(1);
        Ok((candidate, guard))
    }
    /// Whether the guard was issued by this exact endpoint.
    #[must_use]
    pub fn owns(self: &Arc<Self>, guard: &ListenerGuard) -> bool {
        guard.control.owner.ptr_eq(&Arc::downgrade(self))
    }
    // A clock read and the last drop of an external payload can both reenter.
    // Do neither under the registry lock. Preserve FIFO order and capacity.
    fn prune_pull(&self, only_if_full: bool) {
        // A wall clock may step backwards during sampling. Only apply the
        // reading to messages already present when we requested it.
        let cutoff = {
            let reg = lock(&self.registry);
            if (only_if_full && reg.pull.len() < self.depth)
                || !reg
                    .pull
                    .iter()
                    .any(|entry| entry.message.attributes().ttl() != 0)
            {
                return;
            }
            reg.pull_seq
        };
        let Some(now) = self.wall.now_ms() else {
            // Without a reading, no queued item is known to have expired.
            return;
        };
        let mut expired = Vec::new();
        {
            let mut reg = lock(&self.registry);
            for _ in 0..reg.pull.len() {
                if let Some(entry) = reg.pull.pop_front() {
                    if entry.seq <= cutoff && entry.message.attributes().is_expired_at(now) {
                        expired.push(entry);
                    } else {
                        reg.pull.push_back(entry);
                    }
                }
            }
        }
        self.metrics
            .add_expired(u64::try_from(expired.len()).unwrap_or(u64::MAX));
    }

    /// Enqueue for every matching subscription or the pull queue in one acceptance turn.
    /// # Errors
    /// Expired or invalid input, or insufficient queue credit.
    pub fn publish(
        self: &Arc<Self>,
        authority: &LocalAuthority,
        message: UMessage,
        witness: &AtomicBool,
    ) -> Result<ListenerDelivery, UStatus> {
        // Byte owners and clocks may reenter. Finish both calls before locking.
        message.try_payload()?;
        self.prune_pull(true);
        self.metrics.fresh(message.attributes(), &*self.wall)?;
        let mut reg = lock(&self.registry);
        let targets = loop {
            let targets = reg
                .listeners
                .iter()
                .filter(|e| {
                    !e.mailbox.control.closed() && e.filter.accepts(authority, message.attributes())
                })
                .map(|e| e.mailbox.clone())
                .collect::<Vec<_>>();
            let full = targets.iter().any(|m| m.is_full());
            // Guards can close without the registry lock. Each retry excludes
            // at least one generation, since a closed generation never reopens.
            if targets.iter().any(|m| m.control.closed()) {
                continue;
            }
            if full {
                return Err(UCode::ResourceExhausted.into());
            }
            break targets;
        };
        if targets.is_empty() {
            if reg.pull.len() >= self.depth {
                return Err(UCode::ResourceExhausted.into());
            }
            let seq = reg
                .pull_seq
                .checked_add(1)
                .ok_or(UCode::ResourceExhausted)?;
            reg.pull_seq = seq;
            witness.store(true, Ordering::Release);
            reg.pull.push_back(PullEntry { seq, message });
            return Ok(Deliver::from_deliveries(Vec::new()));
        }
        let mut deliveries = Vec::with_capacity(targets.len());
        let copies: Vec<_> = targets.iter().map(|_| message.clone()).collect();
        witness.store(true, Ordering::Release);
        for (mailbox, copy) in targets.into_iter().zip(copies) {
            deliveries.push(mailbox.put(copy));
        }
        drop(reg);
        self.waiters.wake_all();
        Ok(Deliver::from_deliveries(deliveries))
    }
    /// Take the oldest matching pull message. Discard expired matches.
    /// # Errors
    /// No live match, invalid backing storage or unavailable required clock.
    pub fn receive(
        &self,
        authority: &LocalAuthority,
        filter: &MessageFilter,
    ) -> Result<UMessage, UStatus> {
        for _ in 0..self.depth {
            let msg = {
                let mut reg = lock(&self.registry);
                let index = reg
                    .pull
                    .iter()
                    .position(|entry| filter.accepts(authority, entry.message.attributes()))
                    .ok_or(UCode::NotFound)?;
                reg.pull.remove(index).ok_or(UCode::Internal)?.message
            };
            msg.try_payload()?;
            match self.metrics.fresh(msg.attributes(), &*self.wall) {
                Err(e) if e.canonical_code() == Some(UCode::DeadlineExceeded) => continue,
                Err(e) => return Err(e),
                Ok(()) => return Ok(msg),
            }
        }
        Err(UCode::NotFound.into())
    }
    pub(crate) fn queued(&self) -> usize {
        lock(&self.registry).pull.len()
    }
    pub(crate) fn leaving(&self) -> usize {
        lock(&self.registry)
            .listeners
            .iter()
            .filter(|e| e.mailbox.control.ack.load(Ordering::Acquire))
            .count()
    }
    /// Number of registered generations, including those still draining.
    #[must_use]
    pub fn registration_count(&self) -> usize {
        lock(&self.registry).listeners.len()
    }
    /// Active observer registrations across the service and all its mailboxes.
    #[must_use]
    pub fn active_waiter_count(&self) -> usize {
        let list = self.snapshot(usize::MAX);
        list.iter().fold(self.waiters.active_count(), |n, m| {
            n.saturating_add(m.active_waiter_count())
        })
    }
    fn snapshot(&self, limit: usize) -> Vec<Arc<Mailbox>> {
        let mut reg = lock(&self.registry);
        let len = reg.listeners.len();
        if len == 0 {
            return Vec::new();
        }
        let count = len.min(limit);
        let entries = reg
            .listeners
            .iter()
            .cycle()
            .skip(reg.cursor.checked_rem(len).unwrap_or(0))
            .take(count)
            .map(|r| r.mailbox.clone())
            .collect();
        reg.cursor = reg
            .cursor
            .saturating_add(count)
            .checked_rem(len)
            .unwrap_or(0);
        entries
    }
    async fn join(&self, control: &Control) -> Result<(), UStatus> {
        let caller = Frame::current_mailbox();
        if let Some(from) = caller
            && from != control.key
        {
            return Err(UCode::Aborted.into());
        }
        let m = {
            let reg = lock(&self.registry);
            if control.done.load(Ordering::Acquire) {
                return Ok(());
            }
            let target = reg
                .listeners
                .iter()
                .find(|e| e.mailbox.key == control.key)
                .ok_or(UCode::NotFound)?
                .mailbox
                .clone();
            control.close();
            target
        };
        m.close();
        if caller == Some(m.key) {
            return Ok(());
        }
        DrainUntilQuiet::new(m.clone()).await?;
        self.retire(&m);
        self.sweep();
        if control.done.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut waiter = m.waiters.waiter();
        poll_fn(|cx| {
            if Frame::is_active() {
                return Poll::Ready(Err(UCode::Aborted.into()));
            }
            waiter.arm(cx.waker())?;
            // Close may have finished dropping the queue just before we armed.
            self.retire(&m);
            if control.done.load(Ordering::Acquire) {
                Poll::Ready(Ok(()))
            } else {
                Poll::Pending
            }
        })
        .await
    }
    fn retire(&self, m: &Arc<Mailbox>) {
        if !m.control.closed() {
            return;
        }
        if !m.retired.load(Ordering::Acquire) {
            m.close();
        }
        if m.is_running() || !m.retired.load(Ordering::Acquire) {
            return;
        }
        let listener = lock(&m.listener).take();
        if let Some(listener) = listener {
            struct Retiring<'a>(&'a ServiceOwner, &'a Mailbox);
            impl Drop for Retiring<'_> {
                fn drop(&mut self) {
                    let m = self.1;
                    let removed = {
                        let mut reg = lock(&self.0.registry);
                        m.control.done.store(true, Ordering::Release);
                        let removed = reg
                            .listeners
                            .iter()
                            .position(|entry| entry.mailbox.key == m.key)
                            .and_then(|i| reg.listeners.remove(i));
                        if let Some(entry) = &removed
                            && let Some(count) = reg.listener_addrs.get_mut(&entry.listener_addr)
                        {
                            if *count <= 1 {
                                reg.listener_addrs.remove(&entry.listener_addr);
                            } else {
                                *count = count.saturating_sub(1);
                            }
                        }
                        removed
                    };
                    drop(removed);
                    m.waiters.wake_all();
                }
            }
            let _retiring = Retiring(self, m);
            drop(listener);
        }
    }
    fn sweep(&self) {
        let candidates: Vec<Arc<Mailbox>> = {
            let reg = lock(&self.registry);
            reg.listeners
                .iter()
                .filter(|r| {
                    r.mailbox.control.closed()
                        && !r.mailbox.control.done.load(Ordering::Acquire)
                        && (r.mailbox.control.state.load(Ordering::Acquire) & RUNNING == 0)
                })
                .map(|r| r.mailbox.clone())
                .collect()
        };
        for m in candidates {
            self.retire(&m);
        }
    }
    /// Drives the current generation of accepted work, including orphaned sends.
    pub async fn deliver_pending(&self) {
        self.drive_pending().await;
    }

    async fn drive_pending(&self) -> bool {
        let mut pending = Vec::new();
        let mut retired = false;
        for m in self.snapshot(self.limit) {
            self.retire(&m);
            retired |= m.control.done.load(Ordering::Acquire);
            if let Some(d) = m.pending_delivery() {
                pending.push(d);
            }
        }
        let mut driver = Deliver::from_deliveries(pending);
        driver.mode = DriverMode::Sweep { observed: false };
        let _ = (&mut driver).await;
        self.sweep();
        retired || matches!(driver.mode, DriverMode::Sweep { observed: true })
    }
    /// Perform one rotating, bounded pass. A positive limit also prunes
    /// expired pull messages, even with no listeners. A zero limit does nothing.
    pub fn service(&self, cx: &mut Context<'_>, limit: usize) -> usize {
        if limit != 0 {
            self.prune_pull(false);
        }
        let mut count = 0usize;
        for m in self.snapshot(limit) {
            let closing = m.control.closed();
            if closing {
                self.retire(&m);
            }
            if let Some(d) = m.pending_delivery() {
                let mut driver = Deliver::from_deliveries(vec![d]);
                driver.mode = DriverMode::Tick;
                let _ = Pin::new(&mut driver).poll(cx);
                count = count.saturating_add(1);
            } else if closing {
                count = count.saturating_add(1);
            }
        }
        count
    }
    /// Wait for work and drive one pass. Returns `true` after observing a delivery
    /// or retirement. Returns `false` on observer backpressure or if another
    /// driver took the work. Yield to other tasks before retrying, for example
    /// by waiting for the next periodic service tick.
    pub async fn service_once(&self) -> bool {
        let mut waiter = self.waiters.waiter();
        let ready = poll_fn(|cx| {
            let Ok(epoch) = waiter.arm(cx.waker()) else {
                return Poll::Ready(false);
            };
            if self
                .snapshot(self.limit)
                .iter()
                .any(|m| m.control.closed() || m.pending_delivery().is_some())
            {
                return Poll::Ready(true);
            }
            if self.waiters.epoch() != epoch {
                cx.waker().wake_by_ref();
            }
            Poll::Pending
        })
        .await;
        ready && self.drive_pending().await
    }
}

impl fmt::Debug for ListenerDelivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ListenerDelivery(..)")
    }
}
impl fmt::Debug for ListenerMailbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ListenerMailbox(..)")
    }
}
impl ListenerMailbox {
    /// Acquire another counted handle only while this generation is open.
    /// # Errors
    /// The generation has closed or the reference count is exhausted.
    pub fn try_guard(&self) -> Result<ListenerGuard, UStatus> {
        self.control.acquire()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{UAttributes, UUID, UUri};
    use std::sync::Barrier;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    struct Sink;
    impl UListener for Sink {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(std::future::ready(()))
        }
    }

    struct Gate(AtomicBool);
    impl UListener for Gate {
        fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
            Box::pin(poll_fn(|_| {
                if self.0.load(Ordering::Acquire) {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            }))
        }
    }

    #[test]
    fn parked_join_aborts_if_polled_inside_foreign_callback_and_retries_outside() -> TestResult {
        let mut cx = Context::from_waker(Waker::noop());
        let owner = ServiceOwner::try_new(1, 2, 2)?;
        let auth = LocalAuthority::unnamed();
        let topic: UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
        let id = UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0001);
        let filter = MessageFilter::new(&topic, None)?;
        let msg = UMessage::from_parts(UAttributes::publish(id, topic)?, None)?;
        let gate = Arc::new(Gate(AtomicBool::new(false)));
        let (target, guard) = owner.attach(&auth, filter.clone(), gate.clone())?;
        let (peer, _peer_guard) = owner.attach(&auth, filter, Arc::new(Sink))?;
        let mut send = owner.publish(&auth, msg, &AtomicBool::new(false))?;
        assert!(Pin::new(&mut send).poll(&mut cx).is_pending());

        let mut wait = Box::pin(guard.unregister());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        let frame = Frame::enter(peer.key);
        assert!(matches!(
            wait.as_mut().poll(&mut cx),
            Poll::Ready(Err(e)) if e.canonical_code() == Some(UCode::Aborted)
        ));
        drop(frame);
        assert_eq!(owner.active_waiter_count(), 0);

        gate.0.store(true, Ordering::Release);
        owner.service(&mut cx, 2);
        assert_eq!(
            Box::pin(guard.unregister()).as_mut().poll(&mut cx),
            Poll::Ready(Ok(()))
        );
        assert_eq!(target.active_waiter_count(), 0);
        Ok(())
    }

    #[test]
    fn prune_pull_excludes_admissions_after_clock_snapshot() -> TestResult {
        struct Clock {
            base: u64,
            sample: AtomicBool,
            gate: Barrier,
        }
        impl WallClock for Clock {
            fn now_ms(&self) -> Option<u64> {
                if self.sample.swap(false, Ordering::SeqCst) {
                    let stale = self.base.checked_add(51);
                    self.gate.wait();
                    self.gate.wait();
                    return stale;
                }
                Some(self.base)
            }
        }
        let id = |n: u64| UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0000 | n);
        let topic: UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
        let message = |n| {
            UMessage::from_parts(
                UAttributes::publish(id(n), topic.clone())?.with_ttl(50),
                None,
            )
        };
        let clock = Arc::new(Clock {
            base: id(1).timestamp_ms(),
            sample: AtomicBool::new(false),
            gate: Barrier::new(2),
        });
        let owner = ServiceOwner::with_clock(2, 1, 1, clock.clone())?;
        let authority = LocalAuthority::unnamed();
        let send = |msg| owner.publish(&authority, msg, &AtomicBool::new(false));
        drop(send(message(1)?)?);
        let new = message(2)?;
        clock.sample.store(true, Ordering::SeqCst);
        let admitted = std::thread::scope(|scope| {
            scope.spawn(|| owner.prune_pull(false));
            clock.gate.wait();
            let result = send(new.clone());
            clock.gate.wait();
            result
        });
        drop(admitted?);
        assert_eq!(owner.queued(), 1);
        assert_eq!(
            owner.receive(&authority, &MessageFilter::new(&topic, None)?)?,
            new
        );
        Ok(())
    }

    #[test]
    fn caller_error_last_drop_and_contender_drop_stay_unlocked() -> Result<(), UStatus> {
        let owner = ServiceOwner::try_new(1, 2, 1)?;
        let parked = Mailbox::try_new(Arc::new(Sink), 1, &owner)?;
        let busy = Mailbox::try_new(Arc::new(Sink), 1, &owner)?;
        lock(&parked.state).callback = Callback::Polling;
        let mut occupied = busy.waiters.waiter();
        occupied.arm(Waker::noop())?;
        let mut driver = Deliver::new([WorkItem::Drain(parked.clone()), WorkItem::Drain(busy)]);
        let result = Pin::new(&mut driver).poll(&mut Context::from_waker(Waker::noop()));
        assert!(
            matches!(result, Poll::Ready(Err(e)) if e.canonical_code() == Some(UCode::ResourceExhausted))
        );
        assert_eq!(parked.active_waiter_count(), 0);
        assert!(lock(&driver.signal.task).is_none());

        // Last guard drop needs no registry lock and closes admission.
        let guard = parked.try_guard()?;
        let _registry = lock(&owner.registry);
        drop(guard);
        assert!(parked.control.closed());
        assert!(!parked.control.start());
        assert!(parked.try_guard().is_err());
        drop(_registry);

        // Displaced contender waker drops outside both mailbox and slab locks.
        struct Inspect(Arc<Mailbox>, Arc<AtomicBool>);
        impl Wake for Inspect {
            fn wake(self: Arc<Self>) {
                self.0.waiters.wake_all();
            }
        }
        impl Drop for Inspect {
            fn drop(&mut self) {
                self.1.store(
                    self.0.state.try_lock().is_ok() && self.0.contenders.table.try_lock().is_ok(),
                    Ordering::Release,
                );
            }
        }
        let mailbox = Mailbox::try_new(Arc::new(Sink), 1, &ServiceOwner::try_new(1, 1, 8)?)?;
        lock(&mailbox.state).callback = Callback::Polling;
        let mut waiter = WaiterGuard::new(Arc::clone(&mailbox.waiters));
        let mut contender = WaiterGuard::new(Arc::clone(&mailbox.contenders));
        let unlocked = Arc::new(AtomicBool::new(false));
        contender.arm(&Waker::from(Arc::new(Inspect(
            Arc::clone(&mailbox),
            unlocked.clone(),
        ))))?;
        assert!(
            mailbox
                .poll_step(
                    |_| false,
                    &mut Context::from_waker(Waker::noop()),
                    Some(&mut waiter),
                    &mut contender,
                    &mut Vec::new()
                )
                .is_pending()
        );
        assert!(unlocked.load(Ordering::Acquire));
        Ok(())
    }

    #[test]
    fn running_guard_contains_waker_drop_during_unwind_and_includes_drop() -> Result<(), UStatus> {
        struct Fault(Arc<AtomicUsize>, Arc<AtomicUsize>);
        impl Wake for Fault {
            fn wake(self: Arc<Self>) {
                self.1.fetch_add(1, Ordering::SeqCst);
            }
        }
        impl Drop for Fault {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
                std::panic::resume_unwind(Box::new("waker destructor"));
            }
        }
        let owner = ServiceOwner::try_new(1, 1, 2)?;
        let mailbox = Mailbox::try_new(Arc::new(Sink), 1, &owner)?;
        let dropped = Arc::new(AtomicUsize::new(0));
        let woken = Arc::new(AtomicUsize::new(0));
        let mut guards = Vec::new();
        for table in [&mailbox.contenders, &mailbox.waiters, &owner.waiters] {
            let mut guard = table.waiter();
            guard.arm(&Waker::from(Arc::new(Fault(
                dropped.clone(),
                woken.clone(),
            ))))?;
            guards.push(guard);
        }
        lock(&mailbox.state).callback = Callback::Parked(ParkedCallback {
            future: Box::pin(async { std::panic::resume_unwind(Box::new("callback")) }),
            deliveries: Vec::new(),
        });
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut drain = DrainUntilQuiet::new(mailbox.clone());
            let _ = Pin::new(&mut drain).poll(&mut Context::from_waker(Waker::noop()));
        }));
        assert_eq!(
            result
                .err()
                .and_then(|p| p.downcast::<&str>().ok())
                .as_deref(),
            Some(&"callback")
        );
        assert_eq!(
            (woken.load(Ordering::SeqCst), dropped.load(Ordering::SeqCst)),
            (3, 3)
        );
        assert!(!mailbox.is_running());

        struct Check(Weak<Mailbox>);
        impl Future for Check {
            type Output = ();
            fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
                Poll::Ready(())
            }
        }
        impl Drop for Check {
            fn drop(&mut self) {
                assert!(self.0.upgrade().is_some_and(|m| m.is_running()));
            }
        }
        let m2 = Mailbox::try_new(Arc::new(Sink), 1, &ServiceOwner::try_new(1, 1, 8)?)?;
        lock(&m2.state).callback = Callback::Parked(ParkedCallback {
            future: Box::pin(Check(Arc::downgrade(&m2))),
            deliveries: Vec::new(),
        });
        m2.close();
        let mut drain = DrainUntilQuiet::new(m2.clone());
        assert!(
            Pin::new(&mut drain)
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_ready()
        );
        assert!(!m2.is_running());
        Ok(())
    }
}
