// SPDX-License-Identifier: Apache-2.0
//! Bounded, lock-and-snapshot-then-wake/drop waiter slab for transport adapters.
//!
//! All waker invocations and waker drops run strictly outside the slab mutex and inside
//! `catch_unwind`, so a reentrant or panicking `Waker` can neither deadlock the table nor
//! abort an enclosing unwind.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Wake, Waker};

use up_core::UCode;

use crate::status::UStatus;
use crate::transport::spi::CounterU64;

fn wake_isolated(waker: Waker) {
    let _ = catch_unwind(AssertUnwindSafe(move || waker.wake()));
}

pub(crate) fn drop_isolated<T>(value: T) {
    let _ = catch_unwind(AssertUnwindSafe(move || drop(value)));
}

struct Record {
    serial: u64,
    waker: Option<Waker>,
    held: bool,
    pending: bool,
}

impl Drop for Record {
    fn drop(&mut self) {
        if let Some(waker) = self.waker.take() {
            drop_isolated(waker);
        }
    }
}

pub(crate) struct Table {
    epoch: u64,
    records: Vec<Record>,
}

/// Bounded wake table with generation checks and non-reused registration serials.
#[must_use]
pub struct WaiterSlab {
    pub(crate) table: Mutex<Table>,
    limit: usize,
    parent: Option<Weak<Self>>,
    serial: CounterU64,
}

impl fmt::Debug for WaiterSlab {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaiterSlab")
            .field("limit", &self.limit)
            .field("active", &self.active_count())
            .finish()
    }
}

impl WaiterSlab {
    /// Allocate a bounded waiter table with exact capacity `limit`.
    ///
    /// # Errors
    /// `INVALID_ARGUMENT` if `limit == 0`, or `RESOURCE_EXHAUSTED` on allocation failure.
    pub fn try_new(limit: usize) -> Result<Arc<Self>, UStatus> {
        Self::build(limit, None)
    }

    pub(crate) fn with_parent(parent: Arc<Self>) -> Result<Arc<Self>, UStatus> {
        Self::build(parent.limit, Some(Arc::downgrade(&parent)))
    }

    fn build(limit: usize, parent: Option<Weak<Self>>) -> Result<Arc<Self>, UStatus> {
        if limit == 0 {
            return Err(UCode::InvalidArgument.into());
        }
        let mut records = Vec::new();
        records
            .try_reserve_exact(limit)
            .map_err(|_| UCode::ResourceExhausted)?;
        Ok(Arc::new(Self {
            table: Mutex::new(Table { epoch: 0, records }),
            limit,
            parent,
            serial: CounterU64::new(1),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Create an unarmed waiter guard bound to this slab.
    pub fn waiter(self: &Arc<Self>) -> WaiterGuard {
        WaiterGuard::new(Arc::clone(self))
    }

    /// Number of currently armed registrations.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.lock().records.len()
    }

    /// Monotonic wake epoch incremented on every [`Self::wake_all`].
    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// Select the oldest unheld registration for external waking.
    #[must_use]
    pub fn select(self: &Arc<Self>) -> Option<WakeTicket> {
        let mut table = self.lock();
        let index = table
            .records
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.held)
            .min_by_key(|(_, r)| r.serial)
            .map(|(i, _)| i)?;
        let record = table.records.get_mut(index)?;
        let waker = record.waker.as_ref()?.clone();
        record.held = true;
        let serial = record.serial;
        drop(table);
        Some(WakeTicket {
            table: Arc::clone(self),
            serial,
            waker,
            settled: false,
        })
    }

    /// Advance the epoch and wake all armed unheld waiters outside the lock, then walk any parent.
    pub fn wake_all(self: &Arc<Self>) {
        let mut current = Some(Arc::clone(self));
        while let Some(slab) = current {
            let wakers = {
                let mut table = slab.lock();
                table.epoch = table.epoch.saturating_add(1);
                let mut ready = Vec::new();
                let mut i = 0usize;
                while let Some(record) = table.records.get_mut(i) {
                    if record.held {
                        record.pending = true;
                        i = i.saturating_add(1);
                    } else if let Some(waker) = table.records.swap_remove(i).waker.take() {
                        ready.push(waker);
                    }
                }
                ready
            };
            for waker in wakers {
                wake_isolated(waker);
            }
            current = slab.parent.as_ref().and_then(Weak::upgrade);
        }
    }
}

impl Wake for WaiterSlab {
    fn wake(self: Arc<Self>) {
        self.wake_all();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wake_all();
    }
}

/// Selected readiness. Acknowledgement affects only this serial.
/// ```compile_fail,E0599
/// fn duplicate(ticket: up_rust::transport::spi::WakeTicket) { let _ = ticket.clone(); }
/// ```
#[must_use]
pub struct WakeTicket {
    table: Arc<WaiterSlab>,
    serial: u64,
    waker: Waker,
    settled: bool,
}

impl fmt::Debug for WakeTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WakeTicket(..)")
    }
}

impl WakeTicket {
    /// Borrow the selected wake outside the serializer.
    #[must_use]
    pub fn waker(&self) -> &Waker {
        &self.waker
    }

    /// Confirm notification or restore the registration for a later sweep.
    pub fn acknowledge(mut self, signaled: bool) {
        self.finish(signaled);
    }

    fn finish(&mut self, success: bool) {
        if self.settled {
            return;
        }
        self.settled = true;
        let mut state = self.table.lock();
        let Some(index) = state.records.iter().position(|r| r.serial == self.serial) else {
            return;
        };
        if success {
            let old = state.records.swap_remove(index);
            drop(state);
            drop_isolated(old);
        } else if let Some(record) = state.records.get_mut(index) {
            if record.pending {
                let mut old = state.records.swap_remove(index);
                let waker = old.waker.take();
                drop(state);
                if let Some(waker) = waker {
                    wake_isolated(waker);
                }
            } else {
                record.held = false;
            }
        }
    }
}

impl Drop for WakeTicket {
    fn drop(&mut self) {
        self.finish(false);
        let old = std::mem::replace(&mut self.waker, Waker::noop().clone());
        drop_isolated(old);
    }
}

/// Move-only waiter. Drop removes exactly its current registration.
/// ```compile_fail,E0599
/// fn duplicate(guard: up_rust::transport::spi::WaiterGuard) { let _ = guard.clone(); }
/// ```
#[must_use]
pub struct WaiterGuard {
    table: Arc<WaiterSlab>,
    serial: Option<u64>,
    slot_hint: usize,
}

impl fmt::Debug for WaiterGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WaiterGuard(..)")
    }
}

impl WaiterGuard {
    /// Create an unarmed wait.
    pub fn new(table: Arc<WaiterSlab>) -> Self {
        Self {
            table,
            serial: None,
            slot_hint: 0,
        }
    }

    fn locate(records: &[Record], serial: u64, slot_hint: usize) -> Option<usize> {
        if records.get(slot_hint).is_some_and(|r| r.serial == serial) {
            return Some(slot_hint);
        }
        records.iter().rposition(|r| r.serial == serial)
    }

    /// Install or replace the wake before rechecking the underlying predicate.
    ///
    /// # Errors
    /// Saturation or serial exhaustion leaves any previous registration unchanged.
    pub fn arm(&mut self, waker: &Waker) -> Result<u64, UStatus> {
        let waker = waker.clone();
        let mut table = self.table.lock();
        let prior = self
            .serial
            .and_then(|serial| Self::locate(&table.records, serial, self.slot_hint));
        if prior.is_none() && table.records.len() >= self.table.limit {
            drop(table);
            drop_isolated(waker);
            return Err(UCode::ResourceExhausted.into());
        }
        let serial = match self.table.serial.issue_nonzero() {
            Ok(serial) => serial,
            Err(err) => {
                drop(table);
                drop_isolated(waker);
                return Err(err);
            }
        };
        let old = prior.map(|i| table.records.swap_remove(i));
        let slot = table.records.len();
        table.records.push(Record {
            serial,
            waker: Some(waker),
            held: false,
            pending: false,
        });
        self.serial = Some(serial);
        self.slot_hint = slot;
        let epoch = table.epoch;
        drop(table);
        drop_isolated(old);
        Ok(epoch)
    }

    /// Cancel this operation without disturbing its successors.
    pub fn cancel(&mut self) {
        if let Some(serial) = self.serial.take() {
            let mut table = self.table.lock();
            let old = Self::locate(&table.records, serial, self.slot_hint)
                .map(|i| table.records.swap_remove(i));
            drop(table);
            drop_isolated(old);
        }
    }
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn serial_exhaustion_keeps_existing_wait() -> Result<(), UStatus> {
        let slab = Arc::new(WaiterSlab {
            table: Mutex::new(Table {
                epoch: 0,
                records: Vec::with_capacity(1),
            }),
            limit: 1,
            parent: None,
            serial: CounterU64::new(u64::MAX),
        });
        let mut guard = slab.waiter();
        guard.arm(Waker::noop())?;
        assert_eq!(
            guard
                .arm(Waker::noop())
                .err()
                .and_then(|e| e.canonical_code()),
            Some(UCode::ResourceExhausted)
        );
        assert_eq!(slab.active_count(), 1);
        Ok(())
    }

    #[test]
    fn replace_cancel_and_aba_ticket_safety() -> Result<(), UStatus> {
        let slab = WaiterSlab::try_new(1)?;
        let a = Arc::new(Count(AtomicUsize::new(0)));
        let b = Arc::new(Count(AtomicUsize::new(0)));
        let mut guard = slab.waiter();
        guard.arm(&Waker::from(Arc::clone(&a)))?;
        let stale = slab.select().ok_or(UCode::Internal)?;
        // Replacing while selected creates a fresh serial; settling the old ticket is a no-op.
        guard.arm(&Waker::from(Arc::clone(&b)))?;
        stale.acknowledge(true);
        assert_eq!(slab.active_count(), 1);
        slab.wake_all();
        assert_eq!(
            (a.0.load(Ordering::SeqCst), b.0.load(Ordering::SeqCst)),
            (0, 1)
        );
        assert_eq!(slab.active_count(), 0);
        guard.cancel();
        assert_eq!(slab.active_count(), 0);
        Ok(())
    }

    #[test]
    fn signal_successor_and_reentry() -> Result<(), UStatus> {
        struct Reenter(Arc<WaiterSlab>, AtomicBool);
        impl Wake for Reenter {
            fn wake(self: Arc<Self>) {
                self.1.store(true, Ordering::SeqCst);
                let mut g = self.0.waiter();
                let _ = g.arm(Waker::noop());
                g.cancel();
            }
        }
        let slab = WaiterSlab::try_new(2)?;
        let reenter = Arc::new(Reenter(Arc::clone(&slab), AtomicBool::new(false)));
        let sibling = Arc::new(Count(AtomicUsize::new(0)));
        let mut g1 = slab.waiter();
        let mut g2 = slab.waiter();
        g1.arm(&Waker::from(Arc::clone(&reenter)))?;
        g2.arm(&Waker::from(Arc::clone(&sibling)))?;
        slab.wake_all();
        assert!(reenter.1.load(Ordering::SeqCst));
        assert_eq!(sibling.0.load(Ordering::SeqCst), 1);
        assert_eq!(slab.active_count(), 0);
        Ok(())
    }

    #[test]
    fn selected_wake_survives_negative_ack_drop_and_panicking_neighbor() -> Result<(), UStatus> {
        struct PanickingWake;
        impl Wake for PanickingWake {
            fn wake(self: Arc<Self>) {
                std::panic::resume_unwind(Box::new("wake boom"));
            }
        }
        let slab = WaiterSlab::try_new(2)?;
        let first = Arc::new(Count(AtomicUsize::new(0)));
        let mut g1 = slab.waiter();
        let mut g2 = slab.waiter();
        g1.arm(&Waker::from(Arc::clone(&first)))?;
        g2.arm(&Waker::from(Arc::new(PanickingWake)))?;

        // Select `first`, then run `wake_all`: PanickingWake panics harmlessly and is removed,
        // while `first` latches `pending = true` and wakes on negative ack!
        let ticket = slab.select().ok_or(UCode::Internal)?;
        slab.wake_all();
        assert_eq!(first.0.load(Ordering::SeqCst), 0);
        assert_eq!(slab.active_count(), 1);
        ticket.acknowledge(false);
        assert_eq!(first.0.load(Ordering::SeqCst), 1);
        assert_eq!(slab.active_count(), 0);

        // Drop without acknowledge restores unnotified registration.
        g1.arm(&Waker::from(Arc::clone(&first)))?;
        let t2 = slab.select().ok_or(UCode::Internal)?;
        drop(t2);
        assert_eq!(slab.active_count(), 1);
        let t3 = slab.select().ok_or(UCode::Internal)?;
        t3.waker().wake_by_ref();
        t3.acknowledge(true);
        assert_eq!(first.0.load(Ordering::SeqCst), 2);
        assert_eq!(slab.active_count(), 0);
        Ok(())
    }

    #[test]
    fn panicking_last_drop_preserves_sibling_and_parent() -> Result<(), UStatus> {
        struct PanicDrop(Arc<AtomicUsize>);
        impl Wake for PanicDrop {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        impl Drop for PanicDrop {
            fn drop(&mut self) {
                std::panic::resume_unwind(Box::new("drop boom"));
            }
        }
        let parent = WaiterSlab::try_new(2)?;
        let child = WaiterSlab::with_parent(Arc::clone(&parent))?;
        let bad_woken = Arc::new(AtomicUsize::new(0));
        let sibling = Arc::new(Count(AtomicUsize::new(0)));
        let parent_waker = Arc::new(Count(AtomicUsize::new(0)));
        let mut gc1 = child.waiter();
        let mut gc2 = child.waiter();
        let mut gp = parent.waiter();
        gc1.arm(&Waker::from(Arc::new(PanicDrop(Arc::clone(&bad_woken)))))?;
        gc2.arm(&Waker::from(Arc::clone(&sibling)))?;
        gp.arm(&Waker::from(Arc::clone(&parent_waker)))?;
        child.wake_all();
        assert_eq!(bad_woken.load(Ordering::SeqCst), 1);
        assert_eq!(sibling.0.load(Ordering::SeqCst), 1);
        assert_eq!(parent_waker.0.load(Ordering::SeqCst), 1);
        assert_eq!((child.active_count(), parent.active_count()), (0, 0));
        Ok(())
    }
}
