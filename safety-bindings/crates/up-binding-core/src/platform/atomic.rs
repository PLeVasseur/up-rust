// SPDX-License-Identifier: Apache-2.0
#![deny(unsafe_op_in_unsafe_fn)]

//! Bounded operations with 32-bit atomic words. Without CAS the constructors or operations refuse.
use crate::custody::CustodyRefused;
#[cfg(target_has_atomic = "32")]
use crate::platform::align::CacheAligned;
use crate::platform::align::{Align4, Align64, Alignment};
#[cfg(not(target_has_atomic = "32"))]
use crate::platform::REFUSAL_UNIMPLEMENTED;
#[cfg(target_has_atomic = "32")]
use crate::platform::{
    REFUSAL_ABORTED, REFUSAL_DATA_LOSS, REFUSAL_FAILED_PRECONDITION, REFUSAL_INVALID_ARGUMENT,
    REFUSAL_OUT_OF_RANGE, REFUSAL_RESOURCE_EXHAUSTED,
};
#[cfg(target_has_atomic = "32")]
use crate::sync::{fence, AtomicU32, Ordering};
use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;
use core::ptr::NonNull;
use up_core::RefusalCode;

#[cfg(target_has_atomic = "32")]
const MAX_VALID_EVEN_VERSION: u32 = 0xFFFF_FFFC;
#[cfg(target_has_atomic = "32")]
const COUNTER_BUSY_BIT: u32 = 1;
#[cfg(target_has_atomic = "32")]
const COUNTER_EXHAUSTED_BIT: u32 = 2;
#[cfg(target_has_atomic = "32")]
const COUNTER_SEQ_STEP: u32 = 4;

/// Wait-free bounded single-producer / single-consumer ring of `u32` ledger keys
/// (NEVER raw pointers!). Power-of-two `0 < N < 2^31`; wrapping `u32` `head`/`tail`
/// with occupancy `tail.wrapping_sub(head) <= N` and index mask `N - 1`.
///
/// On targets with 32-bit atomics, the native `#[repr(C)]` layout uses a stride of
/// `size_of::<CacheAligned<AtomicU32, A>>()`, equal to `max(A::BYTES, align_of::<AtomicU32>())`.
/// For `Align1` this is four bytes. The layout guarantees
/// * `offset_of!(Self, head) == 0`
/// * `offset_of!(Self, tail) == stride`
/// * `offset_of!(Self, cells) == 2 * stride`
/// * Bit-for-bit identical layout across 32-bit (e.g. Cortex-R52) and 64-bit (e.g. Cortex-A55) cores
/// * All-zero `const fn new()` residing cleanly in `.bss` (`0 B .data`).
///
/// Ordering:
/// * `try_push_notify` / `try_push`: load `tail` (`Relaxed`), load `head` (`Acquire`), check
///   `tail.wrapping_sub(head) < N`, store cell (`Relaxed`), store `tail.wrapping_add(1)` (`Release`).
/// * `try_pop_notify` / `try_pop`: load `head` (`Relaxed`), load `tail` (`Acquire`), check
///   `head != tail`, load cell (`Relaxed`), store `head.wrapping_add(1)` (`Release`).
#[must_use]
#[repr(C)]
pub struct SpscRing<const N: usize, A: Alignment = Align64> {
    #[cfg(target_has_atomic = "32")]
    head: CacheAligned<AtomicU32, A>,
    #[cfg(target_has_atomic = "32")]
    tail: CacheAligned<AtomicU32, A>,
    #[cfg(target_has_atomic = "32")]
    cells: CacheAligned<[AtomicU32; N], A>,
    #[cfg(not(target_has_atomic = "32"))]
    _align: [A; 0],
}

/// Unique non-`Clone` producer endpoint borrowing [`SpscRing`].
#[must_use]
pub struct Producer<'a, const N: usize, A: Alignment = Align64> {
    ring: &'a SpscRing<N, A>,
}

/// Unique non-`Clone` consumer endpoint borrowing [`SpscRing`].
#[must_use]
pub struct Consumer<'a, const N: usize, A: Alignment = Align64> {
    ring: &'a SpscRing<N, A>,
}

impl<const N: usize, A: Alignment> SpscRing<N, A> {
    const VALID_CAPACITY: () = assert!(
        N.is_power_of_two() && N < (1usize << 31),
        "SpscRing capacity N must be a power of two in 1..2^31",
    );

    /// Construct an empty, all-zero ring at compile time (resides in `.bss` with `0 B .data`).
    ///
    /// Fails to compile if `N == 0`, `!N.is_power_of_two()`, or `N >= 2^31`.
    ///
    /// ```compile_fail,E0080
    /// use up_binding_core::platform::SpscRing;
    /// let _bad: SpscRing<3> = SpscRing::new();
    /// ```
    #[cfg(not(loom))]
    pub const fn new() -> Self {
        let () = Self::VALID_CAPACITY;
        Self {
            #[cfg(target_has_atomic = "32")]
            head: CacheAligned::new(AtomicU32::new(0)),
            #[cfg(target_has_atomic = "32")]
            tail: CacheAligned::new(AtomicU32::new(0)),
            #[cfg(target_has_atomic = "32")]
            cells: CacheAligned::new([const { AtomicU32::new(0) }; N]),
            #[cfg(not(target_has_atomic = "32"))]
            _align: [],
        }
    }

    /// Construct an empty ring under `--cfg loom` model checking.
    #[cfg(loom)]
    pub fn new() -> Self {
        let () = Self::VALID_CAPACITY;
        Self {
            #[cfg(target_has_atomic = "32")]
            head: CacheAligned::new(AtomicU32::new(0)),
            #[cfg(target_has_atomic = "32")]
            tail: CacheAligned::new(AtomicU32::new(0)),
            #[cfg(target_has_atomic = "32")]
            cells: CacheAligned::new(core::array::from_fn(|_| AtomicU32::new(0))),
            #[cfg(not(target_has_atomic = "32"))]
            _align: [],
        }
    }

    /// Construct a ring iff `N > 0`, `N.is_power_of_two()`, `N < (1usize << 31)`, and 32-bit atomics exist.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` on bad `N`; `Unimplemented` without `target_has_atomic = "32"`).
    #[cfg(not(loom))]
    pub const fn try_new() -> Result<Self, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if !N.is_power_of_two() || N >= 1usize << 31 {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            Ok(Self {
                head: CacheAligned::new(AtomicU32::new(0)),
                tail: CacheAligned::new(AtomicU32::new(0)),
                cells: CacheAligned::new([const { AtomicU32::new(0) }; N]),
            })
        }
    }

    /// Construct a ring under `--cfg loom` model checking.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` on bad `N`; `Unimplemented` without `target_has_atomic = "32"`).
    #[cfg(loom)]
    pub fn try_new() -> Result<Self, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if !N.is_power_of_two() || N >= 1usize << 31 {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            Ok(Self {
                head: CacheAligned::new(AtomicU32::new(0)),
                tail: CacheAligned::new(AtomicU32::new(0)),
                cells: CacheAligned::new(core::array::from_fn(|_| AtomicU32::new(0))),
            })
        }
    }

    /// Fixed slot capacity `N`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Requested marker alignment in bytes. The physical cursor stride is at least four bytes.
    #[must_use]
    pub const fn align_bytes() -> usize {
        A::BYTES
    }

    /// Approximate queued item count (`<= N`).
    #[must_use]
    pub fn len(&self) -> usize {
        #[cfg(not(target_has_atomic = "32"))]
        {
            0
        }
        #[cfg(target_has_atomic = "32")]
        {
            let head = self.head.load(Ordering::Acquire);
            let tail = self.tail.load(Ordering::Acquire);
            let count = tail.wrapping_sub(head) as usize;
            if count > N {
                N
            } else {
                count
            }
        }
    }

    #[cfg(all(target_has_atomic = "32", kani, not(loom)))]
    pub(crate) fn seed_cursor_for_wrap_check(&self, start: u32) {
        self.head.store(start, Ordering::Relaxed);
        self.tail.store(start, Ordering::Relaxed);
    }

    /// Seed initial `head`/`tail` cursor before spawning Loom threads to test `u32::MAX` wrap.
    #[cfg(all(target_has_atomic = "32", loom))]
    pub fn seed_cursor_for_wrap_check(&self, start: u32) {
        self.head.store(start, Ordering::Relaxed);
        self.tail.store(start, Ordering::Relaxed);
    }

    /// Loom-only single-producer push delegating directly to [`Producer::try_push`].
    ///
    /// # Errors
    /// As for [`Producer::try_push`].
    #[cfg(loom)]
    pub fn loom_try_push(&self, key: u32) -> Result<(), CustodyRefused<RefusalCode, u32>> {
        let mut tx = Producer { ring: self };
        tx.try_push(key)
    }

    /// Loom-only single-consumer pop delegating directly to [`Consumer::try_pop`].
    #[cfg(loom)]
    #[must_use]
    pub fn loom_try_pop(&self) -> Option<u32> {
        let mut rx = Consumer { ring: self };
        rx.try_pop()
    }

    /// Loom-only relaxed cursor inspection after threads join.
    #[cfg(all(target_has_atomic = "32", loom))]
    #[must_use]
    pub fn loom_cursors(&self) -> (u32, u32) {
        (
            self.head.load(Ordering::Relaxed),
            self.tail.load(Ordering::Relaxed),
        )
    }

    /// True iff no items are currently observed in the ring.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True iff `N` items are currently observed in the ring.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.len() >= N
    }

    /// Split `&mut self` into unique non-`Clone` producer and consumer handles (zero `unsafe`).
    pub fn split(&mut self) -> (Producer<'_, N, A>, Consumer<'_, N, A>) {
        (Producer { ring: self }, Consumer { ring: self })
    }

    /// Attach a unique [`Producer`] endpoint to an existing shared-memory [`SpscRing`] (for example
    /// fixed-address linker-placed SRAM shared across asymmetric 32-bit Cortex-R52 and 64-bit
    /// Cortex-A55 cores).
    ///
    /// # Safety
    /// * `ptr` MUST point to a live, initialized, properly aligned `SpscRing<N, A>` valid for the
    ///   entire lifetime `'a`.
    /// * At most ONE [`Producer`] may exist for that ring across all cores/processes during `'a`,
    ///   and no `&mut SpscRing<N, A>` may coexist with it.
    /// * Peer cores MUST agree on `N`, `A::BYTES`, and the `#[repr(C)]` `AtomicU32` layout, and
    ///   issue any required cross-cluster [`HardwareBarrier`](crate::platform::HardwareBarrier) /
    ///   [`CacheMaintenance`](crate::platform::CacheMaintenance) operations outside the Inner
    ///   Shareable domain.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `N` is invalid or `ptr` is misaligned for
    /// `SpscRing<N, A>`; `Unimplemented` without `target_has_atomic = "32"`).
    #[allow(unsafe_code)]
    pub unsafe fn attach_producer<'a>(
        ptr: NonNull<Self>,
    ) -> Result<Producer<'a, N, A>, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = ptr;
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if !N.is_power_of_two() || N >= (1usize << 31) || !ptr.as_ptr().is_aligned() {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            // SAFETY: Caller guarantees `ptr` references a live, initialized, aligned `SpscRing<N, A>`
            // for `'a` with unique producer exclusivity and no conflicting `&mut` borrow.
            let ring = unsafe { ptr.as_ref() };
            Ok(Producer { ring })
        }
    }

    /// Attach a unique [`Consumer`] endpoint to an existing shared-memory [`SpscRing`] (for example
    /// fixed-address linker-placed SRAM shared across asymmetric 32-bit Cortex-R52 and 64-bit
    /// Cortex-A55 cores).
    ///
    /// # Safety
    /// * `ptr` MUST point to a live, initialized, properly aligned `SpscRing<N, A>` valid for the
    ///   entire lifetime `'a`.
    /// * At most ONE [`Consumer`] may exist for that ring across all cores/processes during `'a`,
    ///   and no `&mut SpscRing<N, A>` may coexist with it.
    /// * Peer cores MUST agree on `N`, `A::BYTES`, and the `#[repr(C)]` `AtomicU32` layout, and
    ///   issue any required cross-cluster [`HardwareBarrier`](crate::platform::HardwareBarrier) /
    ///   [`CacheMaintenance`](crate::platform::CacheMaintenance) operations outside the Inner
    ///   Shareable domain.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `N` is invalid or `ptr` is misaligned for
    /// `SpscRing<N, A>`; `Unimplemented` without `target_has_atomic = "32"`).
    #[allow(unsafe_code)]
    pub unsafe fn attach_consumer<'a>(
        ptr: NonNull<Self>,
    ) -> Result<Consumer<'a, N, A>, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = ptr;
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if !N.is_power_of_two() || N >= (1usize << 31) || !ptr.as_ptr().is_aligned() {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            // SAFETY: Caller guarantees `ptr` references a live, initialized, aligned `SpscRing<N, A>`
            // for `'a` with unique consumer exclusivity and no conflicting `&mut` borrow.
            let ring = unsafe { ptr.as_ref() };
            Ok(Consumer { ring })
        }
    }
}

impl<const N: usize, A: Alignment> Default for SpscRing<N, A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize, A: Alignment> Producer<'_, N, A> {
    /// Fixed slot capacity `N`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Current occupancy observed from the producer side (`<= N`).
    #[must_use]
    pub fn len(&self) -> usize {
        #[cfg(not(target_has_atomic = "32"))]
        {
            0
        }
        #[cfg(target_has_atomic = "32")]
        {
            let tail = self.ring.tail.load(Ordering::Relaxed);
            let head = self.ring.head.load(Ordering::Acquire);
            tail.wrapping_sub(head) as usize
        }
    }

    /// True iff the ring is observed empty from the producer side.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True iff the ring is observed full from the producer side.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.len() >= N
    }

    /// Push a ledger key. `was_empty` is an advisory pre-publication observation for telemetry.
    /// The consumer can drain the ring before publication. This hint alone MUST NOT suppress a wake.
    ///
    /// If the consumer can sleep, the caller MUST unconditionally signal its latching doorbell
    /// (NVIC `pend`, Embassy `Signal`, FreeRTOS `xTaskNotifyFromISR`, or IPCC IRQ) after every
    /// successful push, including [`Self::try_push`]. The consumer must loop, arming the latch
    /// then rechecking for work before sleeping. Use `SeqCst` exchanges to clear the latch
    /// when arming and set it when signaling, or equivalent platform doorbell ordering.
    ///
    /// # Errors
    /// [`CustodyRefused`] carrying the original `key` (`ResourceExhausted` when full, preserving
    /// unread cells; `Unimplemented` without `target_has_atomic = "32"`).
    pub fn try_push_notify(&mut self, key: u32) -> Result<bool, CustodyRefused<RefusalCode, u32>> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = self.ring;
            Err(CustodyRefused::from_refusal(REFUSAL_UNIMPLEMENTED, key))
        }
        #[cfg(target_has_atomic = "32")]
        {
            let tail = self.ring.tail.load(Ordering::Relaxed);
            let head = self.ring.head.load(Ordering::Acquire);
            if tail.wrapping_sub(head) as usize >= N {
                return Err(CustodyRefused::from_refusal(
                    REFUSAL_RESOURCE_EXHAUSTED,
                    key,
                ));
            }
            let was_empty = tail == head;
            let Some(cell) = self.ring.cells.get(tail as usize & N.wrapping_sub(1)) else {
                return Err(CustodyRefused::from_refusal(REFUSAL_INVALID_ARGUMENT, key));
            };
            cell.store(key, Ordering::Relaxed);
            self.ring
                .tail
                .store(tail.wrapping_add(1), Ordering::Release);
            Ok(was_empty)
        }
    }

    /// Push a ledger key.
    ///
    /// # Errors
    /// [`CustodyRefused`] carrying the original `key` (`ResourceExhausted` when full, preserving
    /// unread cells; `Unimplemented` without `target_has_atomic = "32"`).
    pub fn try_push(&mut self, key: u32) -> Result<(), CustodyRefused<RefusalCode, u32>> {
        self.try_push_notify(key).map(|_| ())
    }
}

impl<const N: usize, A: Alignment> Consumer<'_, N, A> {
    /// Fixed slot capacity `N`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Current occupancy observed from the consumer side (`<= N`).
    #[must_use]
    pub fn len(&self) -> usize {
        #[cfg(not(target_has_atomic = "32"))]
        {
            0
        }
        #[cfg(target_has_atomic = "32")]
        {
            let head = self.ring.head.load(Ordering::Relaxed);
            let tail = self.ring.tail.load(Ordering::Acquire);
            tail.wrapping_sub(head) as usize
        }
    }

    /// True iff the ring is observed empty from the consumer side.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True iff the ring is observed full from the consumer side.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.len() >= N
    }

    /// Inspect the oldest queued key without consuming it, or `None` if empty.
    #[must_use]
    pub fn try_peek(&self) -> Option<u32> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = self.ring;
            None
        }
        #[cfg(target_has_atomic = "32")]
        {
            let head = self.ring.head.load(Ordering::Relaxed);
            if head == self.ring.tail.load(Ordering::Acquire) {
                return None;
            }
            let cell = self.ring.cells.get(head as usize & N.wrapping_sub(1))?;
            Some(cell.load(Ordering::Relaxed))
        }
    }

    /// Pop the oldest key. `was_full` is an advisory pre-publication observation for telemetry.
    /// The producer can fill the ring before publication. This hint alone MUST NOT suppress a wake.
    ///
    /// If the producer can sleep, the caller MUST unconditionally signal its latching doorbell
    /// after every successful pop, including [`Self::try_pop`]. The producer must loop, arming
    /// then rechecking for space before sleeping with the `SeqCst` or equivalent doorbell
    /// ordering described in [`Producer::try_push_notify`].
    #[must_use]
    pub fn try_pop_notify(&mut self) -> Option<(u32, bool)> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = self.ring;
            None
        }
        #[cfg(target_has_atomic = "32")]
        {
            let head = self.ring.head.load(Ordering::Relaxed);
            let tail = self.ring.tail.load(Ordering::Acquire);
            if head == tail {
                return None;
            }
            let was_full = tail.wrapping_sub(head) as usize == N;
            let cell = self.ring.cells.get(head as usize & N.wrapping_sub(1))?;
            let key = cell.load(Ordering::Relaxed);
            self.ring
                .head
                .store(head.wrapping_add(1), Ordering::Release);
            Some((key, was_full))
        }
    }

    /// Pop oldest `key`, or `None` if empty.
    #[must_use]
    pub fn try_pop(&mut self) -> Option<u32> {
        self.try_pop_notify().map(|(key, _)| key)
    }
}

#[cfg(all(target_has_atomic = "32", not(loom)))]
const _: () = {
    use crate::platform::align::{Align1, Align128, Align16, Align32};
    use core::mem::{align_of, offset_of, size_of};

    assert!(offset_of!(SpscRing<2, Align1>, head) == 0);
    assert!(offset_of!(SpscRing<2, Align1>, tail) == 4);
    assert!(offset_of!(SpscRing<2, Align1>, cells) == 8);
    assert!(align_of::<SpscRing<2, Align1>>() == 4);
    assert!(size_of::<SpscRing<2, Align1>>() == 16);

    assert!(offset_of!(SpscRing<4, Align4>, head) == 0);
    assert!(offset_of!(SpscRing<4, Align4>, tail) == 4);
    assert!(offset_of!(SpscRing<4, Align4>, cells) == 8);
    assert!(align_of::<SpscRing<4, Align4>>() == 4);
    assert!(size_of::<SpscRing<4, Align4>>() == 24);

    assert!(offset_of!(SpscRing<4, Align16>, head) == 0);
    assert!(offset_of!(SpscRing<4, Align16>, tail) == 16);
    assert!(offset_of!(SpscRing<4, Align16>, cells) == 32);
    assert!(align_of::<SpscRing<4, Align16>>() == 16);
    assert!(size_of::<SpscRing<4, Align16>>() == 48);

    assert!(offset_of!(SpscRing<4, Align32>, head) == 0);
    assert!(offset_of!(SpscRing<4, Align32>, tail) == 32);
    assert!(offset_of!(SpscRing<4, Align32>, cells) == 64);
    assert!(align_of::<SpscRing<4, Align32>>() == 32);
    assert!(size_of::<SpscRing<4, Align32>>() == 96);

    assert!(offset_of!(SpscRing<4, Align64>, head) == 0);
    assert!(offset_of!(SpscRing<4, Align64>, tail) == 64);
    assert!(offset_of!(SpscRing<4, Align64>, cells) == 128);
    assert!(align_of::<SpscRing<4, Align64>>() == 64);
    assert!(size_of::<SpscRing<4, Align64>>() == 192);

    assert!(offset_of!(SpscRing<8, Align64>, head) == 0);
    assert!(offset_of!(SpscRing<8, Align64>, tail) == 64);
    assert!(offset_of!(SpscRing<8, Align64>, cells) == 128);
    assert!(align_of::<SpscRing<8, Align64>>() == 64);
    assert!(size_of::<SpscRing<8, Align64>>() == 192);

    assert!(offset_of!(SpscRing<4, Align128>, head) == 0);
    assert!(offset_of!(SpscRing<4, Align128>, tail) == 128);
    assert!(offset_of!(SpscRing<4, Align128>, cells) == 256);
    assert!(align_of::<SpscRing<4, Align128>>() == 128);
    assert!(size_of::<SpscRing<4, Align128>>() == 384);
};

/// Opaque published-generation stamp returned by [`SeqLockCopy::try_snapshot_if_newer`] to skip redundant payload copies when unchanged.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[must_use]
pub struct SeqStamp {
    epoch: u32,
    version: u32,
}

impl SeqStamp {
    /// Monotonic rollover epoch observed for this snapshot.
    #[must_use]
    pub const fn epoch(self) -> u32 {
        self.epoch
    }

    /// Even published version (`2..=0xFFFF_FFFC`) observed within [`Self::epoch`].
    #[must_use]
    pub const fn version(self) -> u32 {
        self.version
    }
}

/// Atomic-only seqlock snapshot channel (`WORDS >= 1`; word 0 = byte length, words
/// `1..WORDS` = zero-padded LE 32-bit payload chunks; max payload `min(4 * (WORDS - 1), u32::MAX)`).
///
/// `#[repr(C)]` with `AtomicU32`-only fields guarantees bit-for-bit ABI parity across 32-bit
/// (e.g. Cortex-R52) and 64-bit (e.g. Cortex-A55) cores:
/// * `offset_of!(Self, epoch) == 0`
/// * `offset_of!(Self, version) == 4`
/// * `offset_of!(Self, words) == 8` (`words[0]` = byte length, `words[1..]` = payload words)
/// * All-zero [`Self::new`] resides in `.bss` (`0 B .data`), with optional cache-line alignment `A`
///   (default [`Align4`]; use [`Align64`] or [`Align128`](crate::platform::Align128) for adjacent
///   channels).
///
/// Memory ordering:
/// * **Writer:** claim `odd` version (CAS in [`SeqLockWriter::try_publish`], or monitor-free
///   `store(Relaxed)` in [`SeqLockWriter::try_publish_single_writer_nocas`] for cross-cluster ARM
///   Non-Cacheable SRAM lacking a Global Exclusive Monitor), `fence(Release)`, relaxed `epoch` /
///   `length` / `payload` `AtomicU32` stores, then `version.store(next_even, Release)`.
/// * **Reader:** acquire epoch and version, recheck the epoch, then load the length and payload
///   with relaxed ordering. An acquire fence precedes the final acquire version load and relaxed
///   epoch load. Both stamp words must still match.
///
/// * `(0, 0)` = empty/unpublished (`try_snapshot` fast-fails with `FailedPrecondition`).
/// * Odd `version` = writer active (or dead/interrupted writer quarantining the channel).
/// * Even `version` in `2..=0xFFFF_FFFC` = published; `0xFFFF_FFFE` is never emitted.
/// * At `version == 0xFFFF_FFFC` (`epoch < u32::MAX`), publishing claims `0xFFFF_FFFD`, advances
///   `epoch` by 1, writes length and payload, and publishes `version = 2`.
/// * Terminal `(u32::MAX, 0xFFFF_FFFC)` is rejected before modification with `ResourceExhausted`.
/// * Publication is exclusive to [`SeqLockWriter`] obtained from [`Self::split`] or
///   [`SeqLockWriter::attach`].
#[must_use]
#[repr(C)]
pub struct SeqLockCopy<const WORDS: usize, A: Alignment = Align4> {
    _align: [A; 0],
    #[cfg(target_has_atomic = "32")]
    epoch: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    version: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    words: [AtomicU32; WORDS],
}

/// Exclusive single-writer handle borrowing [`SeqLockCopy`].
///
/// `Send + !Sync + !Clone + !Copy`: enforces single-writer exclusivity statically at compile time.
#[must_use]
pub struct SeqLockWriter<'a, const WORDS: usize, A: Alignment = Align4> {
    channel: &'a SeqLockCopy<WORDS, A>,
    _not_sync: PhantomData<Cell<()>>,
}

/// Shareable reader handle borrowing [`SeqLockCopy`].
#[must_use]
pub struct SeqLockReader<'a, const WORDS: usize, A: Alignment = Align4> {
    channel: &'a SeqLockCopy<WORDS, A>,
}

impl<const WORDS: usize, A: Alignment> Copy for SeqLockReader<'_, WORDS, A> {}

impl<const WORDS: usize, A: Alignment> Clone for SeqLockReader<'_, WORDS, A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<const WORDS: usize, A: Alignment> SeqLockCopy<WORDS, A> {
    const VALID_WORDS: () = assert!(
        WORDS >= 1 && WORDS <= (u32::MAX as usize / 4) + 1,
        "SeqLockCopy requires WORDS >= 1 and 4 * (WORDS - 1) <= u32::MAX",
    );

    /// Construct an empty, all-zero seqlock channel at compile time (resides in `.bss` with `0 B .data`).
    ///
    /// Fails to compile if `WORDS == 0` or `4 * (WORDS - 1) > u32::MAX`.
    ///
    /// ```compile_fail,E0080
    /// use up_binding_core::platform::SeqLockCopy;
    /// let _bad: SeqLockCopy<0> = SeqLockCopy::new();
    /// ```
    #[cfg(not(loom))]
    pub const fn new() -> Self {
        let () = Self::VALID_WORDS;
        Self {
            _align: [],
            #[cfg(target_has_atomic = "32")]
            epoch: AtomicU32::new(0),
            #[cfg(target_has_atomic = "32")]
            version: AtomicU32::new(0),
            #[cfg(target_has_atomic = "32")]
            words: [const { AtomicU32::new(0) }; WORDS],
        }
    }

    /// Construct an empty seqlock channel under `--cfg loom` model checking.
    #[cfg(loom)]
    pub fn new() -> Self {
        let () = Self::VALID_WORDS;
        Self {
            _align: [],
            #[cfg(target_has_atomic = "32")]
            epoch: AtomicU32::new(0),
            #[cfg(target_has_atomic = "32")]
            version: AtomicU32::new(0),
            #[cfg(target_has_atomic = "32")]
            words: core::array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    /// Construct iff `WORDS >= 1`, `4 * (WORDS - 1)` fits `usize`/`u32`, and 32-bit atomics exist.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` or `Unimplemented`).
    #[cfg(not(loom))]
    pub const fn try_new() -> Result<Self, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if WORDS == 0 || WORDS > (u32::MAX as usize / 4).wrapping_add(1) {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            Ok(Self {
                _align: [],
                epoch: AtomicU32::new(0),
                version: AtomicU32::new(0),
                words: [const { AtomicU32::new(0) }; WORDS],
            })
        }
    }

    /// Construct a seqlock channel under `--cfg loom` model checking.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` or `Unimplemented`).
    #[cfg(loom)]
    pub fn try_new() -> Result<Self, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if WORDS == 0 || WORDS > (u32::MAX as usize / 4).wrapping_add(1) {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            Ok(Self {
                _align: [],
                epoch: AtomicU32::new(0),
                version: AtomicU32::new(0),
                words: core::array::from_fn(|_| AtomicU32::new(0)),
            })
        }
    }

    /// Loom-only pre-thread stamp setup to test epoch rollover and terminal exhaustion.
    #[cfg(all(target_has_atomic = "32", loom))]
    pub fn loom_seed_stamp(&self, epoch: u32, version: u32) {
        self.epoch.store(epoch, Ordering::Relaxed);
        self.version.store(version, Ordering::Relaxed);
    }

    /// Loom-only post-join stamp inspection.
    #[cfg(all(target_has_atomic = "32", loom))]
    #[must_use]
    pub fn loom_stamp(&self) -> (u32, u32) {
        (
            self.epoch.load(Ordering::SeqCst),
            self.version.load(Ordering::SeqCst),
        )
    }

    /// Loom-only single-writer CAS publish delegating directly to [`SeqLockWriter::try_publish`].
    ///
    /// # Errors
    /// As for [`SeqLockWriter::try_publish`].
    #[cfg(loom)]
    pub fn loom_try_publish(&self, image: &[u8]) -> Result<(), RefusalCode> {
        let mut w = SeqLockWriter {
            channel: self,
            _not_sync: PhantomData,
        };
        w.try_publish(image)
    }

    /// Loom-only single-writer non-CAS publish delegating directly to
    /// [`SeqLockWriter::try_publish_single_writer_nocas`].
    ///
    /// # Errors
    /// As for [`SeqLockWriter::try_publish_single_writer_nocas`].
    #[cfg(loom)]
    pub fn loom_try_publish_nocas(&self, image: &[u8]) -> Result<(), RefusalCode> {
        let mut w = SeqLockWriter {
            channel: self,
            _not_sync: PhantomData,
        };
        w.try_publish_single_writer_nocas(image)
    }

    /// Maximum payload byte length stored by this channel (`4 * (WORDS - 1)`).
    #[must_use]
    pub const fn max_payload_bytes(&self) -> usize {
        WORDS.saturating_sub(1).saturating_mul(4)
    }

    /// Guaranteed alignment in bytes conferred by `A`.
    #[must_use]
    pub const fn align_bytes() -> usize {
        A::BYTES
    }

    /// Split `&mut self` into an exclusive non-`Clone`, `!Sync` writer handle and a shareable
    /// reader handle.
    pub fn split(&mut self) -> (SeqLockWriter<'_, WORDS, A>, SeqLockReader<'_, WORDS, A>) {
        (
            SeqLockWriter {
                channel: self,
                _not_sync: PhantomData,
            },
            SeqLockReader { channel: self },
        )
    }

    /// Copy one coherent snapshot into disjoint `private` scratch within `attempts` budget.
    /// Fast-fails unpublished `(0, 0)` on attempt 1 and wipes `private` on every refusal.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `attempts == 0`, `FailedPrecondition` if empty,
    /// `Aborted` if retries exhausted or writer active/corrupt, `DataLoss` if stable length
    /// exceeds channel capacity, `OutOfRange` if `private` is shorter than stable published length,
    /// `Unimplemented` without 32-bit atomics).
    pub fn try_snapshot(&self, private: &mut [u8], attempts: u32) -> Result<usize, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        let result = {
            let _ = attempts;
            Err(REFUSAL_UNIMPLEMENTED)
        };
        #[cfg(target_has_atomic = "32")]
        let result = match self.read_snapshot_inner(None, private, attempts) {
            Ok(Some((len, _))) => Ok(len),
            Ok(None) => Err(REFUSAL_ABORTED),
            Err(code) => Err(code),
        };
        if result.is_err() {
            crate::uninit::volatile_zero(private);
        }
        result
    }

    /// Copy a snapshot into `private` only when the channel's published [`SeqStamp`] differs from
    /// `*last`.
    ///
    /// * Returns `Ok(None)` without copying payload or modifying `private` when unchanged.
    /// * Returns `Ok(Some(len))` and updates `*last` on a newer coherent snapshot.
    /// * Wipes `private` on every refusal (leaving `*last` unchanged).
    ///
    /// # Errors
    /// As for [`Self::try_snapshot`].
    pub fn try_snapshot_if_newer(
        &self,
        last: &mut Option<SeqStamp>,
        private: &mut [u8],
        attempts: u32,
    ) -> Result<Option<usize>, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        let result = {
            let _ = (last, attempts);
            Err(REFUSAL_UNIMPLEMENTED)
        };
        #[cfg(target_has_atomic = "32")]
        let result = match self.read_snapshot_inner(*last, private, attempts) {
            Ok(Some((len, stamp))) => {
                *last = Some(stamp);
                Ok(Some(len))
            }
            Ok(None) => Ok(None),
            Err(code) => Err(code),
        };
        if result.is_err() {
            crate::uninit::volatile_zero(private);
        }
        result
    }

    #[cfg(target_has_atomic = "32")]
    fn read_snapshot_inner(
        &self,
        last: Option<SeqStamp>,
        private: &mut [u8],
        attempts: u32,
    ) -> Result<Option<(usize, SeqStamp)>, RefusalCode> {
        if attempts == 0 {
            return Err(REFUSAL_INVALID_ARGUMENT);
        }
        let (length, payload) = self.words.split_first().ok_or(REFUSAL_INVALID_ARGUMENT)?;
        let max_bytes = self.max_payload_bytes();
        for _ in 0..attempts {
            let e1 = self.epoch.load(Ordering::Acquire);
            let v1 = self.version.load(Ordering::Acquire);
            if self.epoch.load(Ordering::Relaxed) != e1 {
                continue;
            }
            if e1 == 0 && v1 == 0 {
                return Err(REFUSAL_FAILED_PRECONDITION);
            }
            if (v1 & 1) != 0 || v1 == 0 || v1 > MAX_VALID_EVEN_VERSION {
                continue;
            }
            let stamp = SeqStamp {
                epoch: e1,
                version: v1,
            };
            if last == Some(stamp) {
                return Ok(None);
            }
            let len = length.load(Ordering::Relaxed) as usize;
            if len <= max_bytes && len <= private.len() {
                let words_needed = len.div_ceil(4);
                if let Some(src_words) = payload.get(..words_needed) {
                    let full_words = len.wrapping_shr(2);
                    let mut offset = 0usize;
                    for word in src_words.iter().take(full_words) {
                        let bytes = word.load(Ordering::Relaxed).to_le_bytes();
                        if let Some(dst) = private.get_mut(offset..offset.wrapping_add(4)) {
                            dst.copy_from_slice(&bytes);
                        }
                        offset = offset.wrapping_add(4);
                    }
                    let rem = len & 3;
                    if rem != 0 {
                        if let Some(last_word) = src_words.get(full_words) {
                            let bytes = last_word.load(Ordering::Relaxed).to_le_bytes();
                            if let (Some(dst), Some(src)) = (
                                private.get_mut(offset..offset.wrapping_add(rem)),
                                bytes.get(..rem),
                            ) {
                                dst.copy_from_slice(src);
                            }
                        }
                    }
                }
            }
            fence(Ordering::Acquire);
            let v2 = self.version.load(Ordering::Acquire);
            let e2 = self.epoch.load(Ordering::Relaxed);
            if v1 != v2 || e1 != e2 {
                continue;
            }
            if len > max_bytes {
                return Err(REFUSAL_DATA_LOSS);
            }
            let Some(tail) = private.get_mut(len..) else {
                return Err(REFUSAL_OUT_OF_RANGE);
            };
            crate::uninit::volatile_zero(tail);
            return Ok(Some((len, stamp)));
        }
        Err(REFUSAL_ABORTED)
    }
}

impl<const WORDS: usize, A: Alignment> Default for SeqLockCopy<WORDS, A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, const WORDS: usize, A: Alignment> SeqLockWriter<'a, WORDS, A> {
    /// Attach a unique [`SeqLockWriter`] handle to an existing shared-memory [`SeqLockCopy`]
    /// (for example fixed-address linker-placed `.ipc_sram` shared across 32-bit Cortex-R52 and
    /// 64-bit Cortex-A55 cores).
    ///
    /// # Safety
    /// * `ptr` MUST point to a live, initialized, properly aligned `SeqLockCopy<WORDS, A>` valid
    ///   for the entire lifetime `'a`.
    /// * At most ONE [`SeqLockWriter`] may exist for that channel across all cores/processes
    ///   during `'a`, and no `&mut SeqLockCopy<WORDS, A>` may coexist with it.
    /// * Peer cores MUST agree on `WORDS`, `A::BYTES`, and the `#[repr(C)]` `AtomicU32` layout,
    ///   and issue any required cross-cluster [`HardwareBarrier`](crate::platform::HardwareBarrier)
    ///   / [`CacheMaintenance`](crate::platform::CacheMaintenance) barriers outside the Inner
    ///   Shareable domain.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `WORDS == 0`, `4 * (WORDS - 1) > u32::MAX`, or `ptr`
    /// is misaligned for `SeqLockCopy<WORDS, A>`; `Unimplemented` without `target_has_atomic = "32"`).
    #[allow(unsafe_code)]
    pub unsafe fn attach(ptr: NonNull<SeqLockCopy<WORDS, A>>) -> Result<Self, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = ptr;
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if WORDS == 0
                || WORDS > (u32::MAX as usize / 4).wrapping_add(1)
                || !ptr.as_ptr().is_aligned()
            {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            // SAFETY: Caller guarantees `ptr` references a live, initialized, aligned
            // `SeqLockCopy<WORDS, A>` for `'a` with single-writer exclusivity.
            let channel = unsafe { ptr.as_ref() };
            Ok(Self {
                channel,
                _not_sync: PhantomData,
            })
        }
    }

    /// Publish `image` atomically via CAS `even -> odd`, `fence(Release)`, relaxed word writes,
    /// and final `Release` even publication.
    ///
    /// At `version == 0xFFFF_FFFC` (`epoch < u32::MAX`), publishes `0xFFFF_FFFD`, advances `epoch`
    /// once, updates length and payload, then publishes `version = 2`. Never emits `0xFFFF_FFFE`.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `image` exceeds capacity, `Aborted` if odd version
    /// is observed or CAS fails, `DataLoss` if an impossible stamp is observed,
    /// `ResourceExhausted` at terminal `(u32::MAX, 0xFFFF_FFFC)`, `Unimplemented` without 32-bit
    /// atomics).
    pub fn try_publish(&mut self, image: &[u8]) -> Result<(), RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = (self.channel, image);
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            self.publish_impl::<true>(image)
        }
    }

    /// Publish `image` without `compare_exchange` (`LDREX`/`STREX`/`LDAXR`/`STXR`) for single-writer
    /// cross-cluster ARM Non-Cacheable SRAM (e.g. Cortex-R52 <-> Cortex-A55) lacking a Global
    /// Exclusive Monitor.
    ///
    /// Relies on the single-writer exclusivity invariant already enforced by `&mut self` (and
    /// [`Self::attach`]'s `# Safety` contract): uses `version.store(odd, Relaxed)` + `fence(Release)`
    /// + relaxed `epoch`/`length`/`payload` stores + `version.store(next_even, Release)`.
    ///
    /// Cross-cluster callers outside one ARM Inner Shareable domain MUST pair publication and
    /// doorbell notifications with [`HardwareBarrier`](crate::platform::HardwareBarrier) (`DSB SY` /
    /// Outer Shareable barrier).
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `image` exceeds capacity, `Aborted` if odd version
    /// is observed, `DataLoss` if an impossible stamp is observed, `ResourceExhausted` at terminal
    /// `(u32::MAX, 0xFFFF_FFFC)`, `Unimplemented` without 32-bit atomics).
    pub fn try_publish_single_writer_nocas(&mut self, image: &[u8]) -> Result<(), RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = (self.channel, image);
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            self.publish_impl::<false>(image)
        }
    }

    #[cfg(target_has_atomic = "32")]
    #[inline(always)]
    fn publish_impl<const USE_CAS: bool>(&mut self, image: &[u8]) -> Result<(), RefusalCode> {
        let (length, payload) = self
            .channel
            .words
            .split_first()
            .ok_or(REFUSAL_INVALID_ARGUMENT)?;
        if image.len() > self.channel.max_payload_bytes() {
            return Err(REFUSAL_INVALID_ARGUMENT);
        }
        let epoch = self.channel.epoch.load(Ordering::Relaxed);
        let version = self.channel.version.load(Ordering::Relaxed);
        if version & 1 != 0 {
            return Err(REFUSAL_ABORTED);
        }
        if version > MAX_VALID_EVEN_VERSION || (epoch > 0 && version == 0) {
            return Err(REFUSAL_DATA_LOSS);
        }
        if epoch == u32::MAX && version == MAX_VALID_EVEN_VERSION {
            return Err(REFUSAL_RESOURCE_EXHAUSTED);
        }
        let odd_version = version.wrapping_add(1);
        if USE_CAS {
            self.channel
                .version
                .compare_exchange(version, odd_version, Ordering::Relaxed, Ordering::Relaxed)
                .map_err(|_| REFUSAL_ABORTED)?;
        } else {
            self.channel.version.store(odd_version, Ordering::Relaxed);
        }
        fence(Ordering::Release);
        let next_version = if version == MAX_VALID_EVEN_VERSION {
            self.channel
                .epoch
                .store(epoch.wrapping_add(1), Ordering::Relaxed);
            2
        } else {
            version.wrapping_add(2)
        };
        length.store(image.len() as u32, Ordering::Relaxed);
        let (chunks, rem) = image.as_chunks::<4>();
        let mut word_iter = payload.iter();
        for &bytes in chunks {
            if let Some(word) = word_iter.next() {
                word.store(u32::from_le_bytes(bytes), Ordering::Relaxed);
            }
        }
        if !rem.is_empty() {
            let bytes = [
                rem.first().copied().unwrap_or(0),
                rem.get(1).copied().unwrap_or(0),
                rem.get(2).copied().unwrap_or(0),
                0,
            ];
            if let Some(word) = word_iter.next() {
                word.store(u32::from_le_bytes(bytes), Ordering::Relaxed);
            }
        }
        for word in word_iter {
            word.store(0, Ordering::Relaxed);
        }
        self.channel.version.store(next_version, Ordering::Release);
        Ok(())
    }
}

impl<'a, const WORDS: usize, A: Alignment> SeqLockReader<'a, WORDS, A> {
    /// Attach a shareable [`SeqLockReader`] handle to an existing shared-memory [`SeqLockCopy`]
    /// (for example fixed-address linker-placed `.ipc_sram` shared across 32-bit Cortex-R52 and
    /// 64-bit Cortex-A55 cores).
    ///
    /// # Safety
    /// * `ptr` MUST point to a live, initialized, properly aligned `SeqLockCopy<WORDS, A>` valid
    ///   for the entire lifetime `'a`, with no conflicting `&mut SeqLockCopy<WORDS, A>` borrow.
    /// * Peer cores MUST agree on `WORDS`, `A::BYTES`, and the `#[repr(C)]` `AtomicU32` layout,
    ///   and issue any required cross-cluster [`HardwareBarrier`](crate::platform::HardwareBarrier)
    ///   / [`CacheMaintenance`](crate::platform::CacheMaintenance) barriers outside the Inner
    ///   Shareable domain.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `WORDS == 0`, `4 * (WORDS - 1) > u32::MAX`, or `ptr`
    /// is misaligned for `SeqLockCopy<WORDS, A>`; `Unimplemented` without `target_has_atomic = "32"`).
    #[allow(unsafe_code)]
    pub unsafe fn attach(ptr: NonNull<SeqLockCopy<WORDS, A>>) -> Result<Self, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = ptr;
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if WORDS == 0
                || WORDS > (u32::MAX as usize / 4).wrapping_add(1)
                || !ptr.as_ptr().is_aligned()
            {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            // SAFETY: Caller guarantees `ptr` references a live, initialized, aligned
            // `SeqLockCopy<WORDS, A>` for `'a` with no conflicting `&mut` borrow.
            let channel = unsafe { ptr.as_ref() };
            Ok(Self { channel })
        }
    }

    /// Copy one coherent snapshot into disjoint `private` scratch within `attempts` budget.
    ///
    /// # Errors
    /// As for [`SeqLockCopy::try_snapshot`].
    pub fn try_snapshot(&self, private: &mut [u8], attempts: u32) -> Result<usize, RefusalCode> {
        self.channel.try_snapshot(private, attempts)
    }

    /// Copy a snapshot into `private` only when the published [`SeqStamp`] differs from `*last`.
    ///
    /// # Errors
    /// As for [`SeqLockCopy::try_snapshot_if_newer`].
    pub fn try_snapshot_if_newer(
        &self,
        last: &mut Option<SeqStamp>,
        private: &mut [u8],
        attempts: u32,
    ) -> Result<Option<usize>, RefusalCode> {
        self.channel.try_snapshot_if_newer(last, private, attempts)
    }
}

#[cfg(all(target_has_atomic = "32", not(loom)))]
const _: () = {
    use crate::platform::align::{Align128, Align32};
    use core::mem::{align_of, offset_of, size_of};

    assert!(offset_of!(SeqLockCopy<3, Align4>, epoch) == 0);
    assert!(offset_of!(SeqLockCopy<3, Align4>, version) == 4);
    assert!(offset_of!(SeqLockCopy<3, Align4>, words) == 8);
    assert!(align_of::<SeqLockCopy<3, Align4>>() == 4);
    assert!(size_of::<SeqLockCopy<3, Align4>>() == 20);

    assert!(offset_of!(SeqLockCopy<9, Align32>, epoch) == 0);
    assert!(offset_of!(SeqLockCopy<9, Align32>, version) == 4);
    assert!(offset_of!(SeqLockCopy<9, Align32>, words) == 8);
    assert!(align_of::<SeqLockCopy<9, Align32>>() == 32);

    assert!(offset_of!(SeqLockCopy<65, Align64>, epoch) == 0);
    assert!(offset_of!(SeqLockCopy<65, Align64>, version) == 4);
    assert!(offset_of!(SeqLockCopy<65, Align64>, words) == 8);
    assert!(align_of::<SeqLockCopy<65, Align64>>() == 64);
    assert!(size_of::<SeqLockCopy<65, Align64>>() == 320);

    assert!(offset_of!(SeqLockCopy<65, Align128>, epoch) == 0);
    assert!(offset_of!(SeqLockCopy<65, Align128>, version) == 4);
    assert!(offset_of!(SeqLockCopy<65, Align128>, words) == 8);
    assert!(align_of::<SeqLockCopy<65, Align128>>() == 128);
};

/// Monotonic 64-bit counter built entirely from 32-bit atomic words (`0` `AtomicU64`).
///
/// `gate` layout:
/// * Bit 0 (`1`): writer busy lock (set only by [`Self::try_issue_nonzero`], NEVER by [`Self::try_load`]).
/// * Bit 1 (`2`): permanently exhausted (`u64::MAX` issued; sticky).
/// * Bits `2..32` (step `4`): wrapping publication sequence counter detecting concurrent updates.
///
/// * [`Self::try_load`] is **lock-free and ISR-safe** (zero `gate` writes, zero CAS): preempting a
///   lower-priority reader NEVER causes spurious `Aborted`, and readers never block issuers.
/// * [`Self::try_issue_nonzero`] uses a single non-spinning `Acquire` CAS (`g -> g | 1`),
///   `fence(Release)`, relaxed `(low, high)` updates, and `Release` unlock advancing sequence by `4`.
/// * Issues `u64::MAX` once, then latches bit 1 (`Release`), refusing all subsequent
///   `try_issue_nonzero` calls with `ResourceExhausted` (never wraps!).
#[must_use]
pub struct PortableCounter64 {
    #[cfg(target_has_atomic = "32")]
    gate: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    low: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    high: AtomicU32,
}

impl PortableCounter64 {
    /// Construct starting at `next` (`0` skips straight to `1` on first `try_issue_nonzero`;
    /// `new(0)` is all-zero and resides in `.bss` with `0 B .data`).
    #[cfg(not(loom))]
    pub const fn new(next: u64) -> Self {
        #[cfg(not(target_has_atomic = "32"))]
        let _ = next;
        Self {
            #[cfg(target_has_atomic = "32")]
            gate: AtomicU32::new(0),
            #[cfg(target_has_atomic = "32")]
            low: AtomicU32::new(next as u32),
            #[cfg(target_has_atomic = "32")]
            high: AtomicU32::new((next >> 32) as u32),
        }
    }

    /// Construct starting at `next` under `--cfg loom` model checking.
    #[cfg(loom)]
    pub fn new(next: u64) -> Self {
        #[cfg(not(target_has_atomic = "32"))]
        let _ = next;
        Self {
            #[cfg(target_has_atomic = "32")]
            gate: AtomicU32::new(0),
            #[cfg(target_has_atomic = "32")]
            low: AtomicU32::new(next as u32),
            #[cfg(target_has_atomic = "32")]
            high: AtomicU32::new((next >> 32) as u32),
        }
    }

    /// Loom-only writer step modeling a 30-bit `gate` wrap across a 32-bit carry.
    #[cfg(all(target_has_atomic = "32", loom))]
    pub fn loom_advance_to(&self, next_gate: u32, val: u64) {
        let g = self.gate.load(Ordering::Relaxed);
        self.gate.store(g | COUNTER_BUSY_BIT, Ordering::Relaxed);
        fence(Ordering::Release);
        self.low.store(val as u32, Ordering::Relaxed);
        self.high.store((val >> 32) as u32, Ordering::Relaxed);
        self.gate.store(next_gate, Ordering::Release);
    }

    /// Lock-free, ISR-safe snapshot of the current 64-bit value (zero CAS, zero `gate` writes).
    ///
    /// Multiple concurrent readers and ISR preemptions of lower-priority readers never contend
    /// with each other. Returns `Err(Aborted)` only if an active [`Self::try_issue_nonzero`] writer
    /// is mid-update or completes concurrently during the read.
    ///
    /// # Errors
    /// [`RefusalCode`] (`Aborted` if a writer is concurrently mutating `(low, high)`,
    /// `Unimplemented` without 32-bit atomics).
    pub fn try_load(&self) -> Result<u64, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            let hi = self.high.load(Ordering::Acquire);
            let g1 = self.gate.load(Ordering::Acquire);
            if g1 & COUNTER_EXHAUSTED_BIT != 0 {
                return Ok(u64::MAX);
            }
            if g1 & COUNTER_BUSY_BIT != 0 {
                return Err(REFUSAL_ABORTED);
            }
            let lo = self.low.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            let g2 = self.gate.load(Ordering::Acquire);
            let hi2 = self.high.load(Ordering::Relaxed);
            if g1 != g2 || hi != hi2 {
                return Err(REFUSAL_ABORTED);
            }
            Ok((u64::from(hi) << 32) | u64::from(lo))
        }
    }

    /// Issue the next strictly positive non-wrapping `u64`; issues `u64::MAX` once then latches exhausted.
    ///
    /// # Errors
    /// [`RefusalCode`] (`Aborted` on writer contention, `ResourceExhausted` once exhausted,
    /// `Unimplemented` without 32-bit atomics).
    pub fn try_issue_nonzero(&self) -> Result<u64, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            let g = self.gate.load(Ordering::Relaxed);
            if g & COUNTER_EXHAUSTED_BIT != 0 {
                return Err(REFUSAL_RESOURCE_EXHAUSTED);
            }
            if g & COUNTER_BUSY_BIT != 0 {
                return Err(REFUSAL_ABORTED);
            }
            self.gate
                .compare_exchange(
                    g,
                    g | COUNTER_BUSY_BIT,
                    Ordering::Acquire,
                    Ordering::Relaxed,
                )
                .map_err(|_| REFUSAL_ABORTED)?;
            let value = (u64::from(self.high.load(Ordering::Relaxed)) << 32)
                | u64::from(self.low.load(Ordering::Relaxed));
            let next = value.max(1);
            fence(Ordering::Release);
            let next_seq = g.wrapping_add(COUNTER_SEQ_STEP);
            if let Some(successor) = next.checked_add(1) {
                self.low.store(successor as u32, Ordering::Relaxed);
                self.high.store((successor >> 32) as u32, Ordering::Relaxed);
                self.gate.store(next_seq, Ordering::Release);
            } else {
                self.gate
                    .store(next_seq | COUNTER_EXHAUSTED_BIT, Ordering::Release);
            }
            Ok(next)
        }
    }
}

impl<const N: usize, A: Alignment> fmt::Debug for Producer<'_, N, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Producer")
            .field("capacity", &N)
            .field("align", &A::BYTES)
            .finish_non_exhaustive()
    }
}

impl<const N: usize, A: Alignment> fmt::Debug for Consumer<'_, N, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Consumer")
            .field("capacity", &N)
            .field("align", &A::BYTES)
            .finish_non_exhaustive()
    }
}

impl<const N: usize, A: Alignment> fmt::Debug for SpscRing<N, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpscRing")
            .field("capacity", &N)
            .field("align", &A::BYTES)
            .finish_non_exhaustive()
    }
}

impl<const WORDS: usize, A: Alignment> fmt::Debug for SeqLockCopy<WORDS, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeqLockCopy")
            .field("capacity", &WORDS)
            .field("align", &A::BYTES)
            .finish_non_exhaustive()
    }
}

impl<const WORDS: usize, A: Alignment> fmt::Debug for SeqLockWriter<'_, WORDS, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeqLockWriter")
            .field("capacity", &WORDS)
            .field("align", &A::BYTES)
            .finish_non_exhaustive()
    }
}

impl<const WORDS: usize, A: Alignment> fmt::Debug for SeqLockReader<'_, WORDS, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeqLockReader")
            .field("capacity", &WORDS)
            .field("align", &A::BYTES)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for PortableCounter64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PortableCounter64").finish_non_exhaustive()
    }
}

#[cfg(all(target_has_atomic = "32", any(test, kani)))]
mod checks {
    use super::*;

    fn wrap(start: u32, first: u32, second: u32) -> Result<(), RefusalCode> {
        let mut ring: SpscRing<2> = SpscRing::try_new()?;
        ring.head.store(start, Ordering::Relaxed);
        ring.tail.store(start, Ordering::Relaxed);
        let (mut tx, mut rx) = ring.split();
        assert_eq!(rx.try_pop(), None);
        assert_eq!(tx.try_push(first), Ok(()));
        assert_eq!(tx.try_push(second), Ok(()));
        assert_eq!(
            tx.try_push(0),
            Err(CustodyRefused::from_refusal(REFUSAL_RESOURCE_EXHAUSTED, 0))
        );
        assert_eq!(rx.try_pop(), Some(first));
        assert_eq!(tx.try_push(0), Ok(()));
        assert_eq!(rx.try_pop(), Some(second));
        assert_eq!(rx.try_pop(), Some(0));
        assert_eq!(rx.try_pop(), None);
        assert_eq!(ring.tail.load(Ordering::Relaxed), start.wrapping_add(3));
        assert_eq!(ring.head.load(Ordering::Relaxed), start.wrapping_add(3));
        Ok(())
    }

    #[test]
    fn ring_wrap_and_full_preserve_order() -> Result<(), RefusalCode> {
        wrap(u32::MAX, 77, 12)?;
        wrap(u32::MAX - 1, 0, u32::MAX)
    }

    #[test]
    fn ring_const_new_doorbells_and_layout_spacing() -> Result<(), RefusalCode> {
        use crate::platform::align::{Align128, Align16, Align32};
        use core::mem::{align_of, offset_of, size_of};

        assert!(offset_of!(SpscRing<4, Align32>, tail) >= 32);
        assert!(offset_of!(SpscRing<4, Align64>, tail) >= 64);
        assert!(offset_of!(SpscRing<4, Align128>, tail) >= 128);
        assert_eq!(offset_of!(SpscRing<4, Align4>, head), 0);
        assert_eq!(offset_of!(SpscRing<4, Align4>, tail), 4);
        assert_eq!(offset_of!(SpscRing<4, Align4>, cells), 8);
        assert_eq!(align_of::<SpscRing<4, Align4>>(), 4);
        assert_eq!(size_of::<SpscRing<4, Align4>>(), 24);

        assert_eq!(offset_of!(SpscRing<4, Align16>, head), 0);
        assert_eq!(offset_of!(SpscRing<4, Align16>, tail), 16);
        assert_eq!(offset_of!(SpscRing<4, Align16>, cells), 32);
        assert_eq!(align_of::<SpscRing<4, Align16>>(), 16);
        assert_eq!(size_of::<SpscRing<4, Align16>>(), 48);

        assert_eq!(offset_of!(SpscRing<4, Align64>, head), 0);
        assert_eq!(offset_of!(SpscRing<4, Align64>, tail), 64);
        assert_eq!(offset_of!(SpscRing<4, Align64>, cells), 128);
        assert_eq!(align_of::<SpscRing<4, Align64>>(), 64);
        assert_eq!(size_of::<SpscRing<4, Align64>>(), 192);

        let mut ring: SpscRing<2, Align64> = SpscRing::new();
        ring.head.store(u32::MAX, Ordering::Relaxed);
        ring.tail.store(u32::MAX, Ordering::Relaxed);
        assert_eq!(ring.capacity(), 2);
        assert!(ring.is_empty());
        assert!(!ring.is_full());
        let (mut tx, mut rx) = ring.split();

        assert_eq!(rx.try_peek(), None);
        assert_eq!(rx.try_pop_notify(), None);

        assert_eq!(tx.try_push_notify(10), Ok(true));
        assert_eq!(tx.len(), 1);
        assert_eq!(rx.try_peek(), Some(10));
        assert_eq!(tx.try_push_notify(20), Ok(false));
        assert!(tx.is_full());
        assert!(rx.is_full());

        let refused = tx
            .try_push_notify(30)
            .err()
            .ok_or(REFUSAL_INVALID_ARGUMENT)?;
        assert_eq!(refused.error(), REFUSAL_RESOURCE_EXHAUSTED);
        assert_eq!(refused.into_inner(), 30);

        let refused_push = tx.try_push(40).err().ok_or(REFUSAL_INVALID_ARGUMENT)?;
        assert_eq!(refused_push.error(), REFUSAL_RESOURCE_EXHAUSTED);
        assert_eq!(refused_push.into_inner(), 40);

        assert_eq!(rx.try_pop_notify(), Some((10, true)));
        assert_eq!(rx.try_peek(), Some(20));
        assert_eq!(rx.try_pop_notify(), Some((20, false)));
        assert!(rx.is_empty());
        assert_eq!(rx.try_pop_notify(), None);
        Ok(())
    }

    #[allow(unsafe_code)]
    #[test]
    fn attach_endpoints_validate_alignment_and_stream_across_threads() -> Result<(), RefusalCode> {
        #[repr(C, align(64))]
        struct Oversized([u8; 256]);
        let buf = Oversized([0u8; 256]);
        let unaligned_ptr = NonNull::from(&buf.0[4]).cast::<SpscRing<4, Align64>>();
        // SAFETY: Alignment check rejects unaligned_ptr before any dereference.
        let bad_align_tx = unsafe { SpscRing::<4, Align64>::attach_producer(unaligned_ptr) };
        assert_eq!(bad_align_tx.err(), Some(REFUSAL_INVALID_ARGUMENT));
        // SAFETY: Alignment check rejects unaligned_ptr before any dereference.
        let bad_align_rx = unsafe { SpscRing::<4, Align64>::attach_consumer(unaligned_ptr) };
        assert_eq!(bad_align_rx.err(), Some(REFUSAL_INVALID_ARGUMENT));

        let aligned_ptr = NonNull::from(&buf.0[0]).cast::<SpscRing<3, Align64>>();
        // SAFETY: Invalid non-power-of-two capacity `N = 3` is rejected before dereference.
        let bad_cap_tx = unsafe { SpscRing::<3, Align64>::attach_producer(aligned_ptr) };
        assert_eq!(bad_cap_tx.err(), Some(REFUSAL_INVALID_ARGUMENT));
        // SAFETY: Invalid non-power-of-two capacity `N = 3` is rejected before dereference.
        let bad_cap_rx = unsafe { SpscRing::<3, Align64>::attach_consumer(aligned_ptr) };
        assert_eq!(bad_cap_rx.err(), Some(REFUSAL_INVALID_ARGUMENT));

        static SHARED_SRAM_RING: SpscRing<4, Align64> = SpscRing::new();
        let ring_ptr = NonNull::from(&SHARED_SRAM_RING);
        // SAFETY: `SHARED_SRAM_RING` is a `'static` initialized aligned `SpscRing<4, Align64>`
        // with exactly one attached producer and one attached consumer.
        let mut tx = unsafe { SpscRing::attach_producer(ring_ptr) }?;
        // SAFETY: Unique consumer endpoint attached to the same `'static` initialized ring.
        let mut rx = unsafe { SpscRing::attach_consumer(ring_ptr) }?;

        let mut push_edges = 0u32;
        let mut pop_edges = 0u32;
        std::thread::scope(|s| {
            let producer = s.spawn(move || {
                let mut edges = 0u32;
                for key in 0..24u32 {
                    loop {
                        match tx.try_push_notify(key) {
                            Ok(was_empty) => {
                                if was_empty {
                                    edges = edges.wrapping_add(1);
                                }
                                break;
                            }
                            Err(refused) => {
                                assert_eq!(refused.error(), REFUSAL_RESOURCE_EXHAUSTED);
                                assert_eq!(refused.into_inner(), key);
                                std::thread::yield_now();
                            }
                        }
                    }
                }
                edges
            });
            for expected in 0..24u32 {
                let (key, was_full) = loop {
                    if let Some(item) = rx.try_pop_notify() {
                        break item;
                    }
                    std::thread::yield_now();
                };
                assert_eq!(key, expected);
                if was_full {
                    pop_edges = pop_edges.wrapping_add(1);
                }
            }
            if let Ok(edges) = producer.join() {
                push_edges = edges;
            }
        });
        assert!(push_edges >= 1);
        assert!(SHARED_SRAM_RING.is_empty());
        let _ = pop_edges;
        Ok(())
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(5)]
    fn kani_spsc_wrap_and_capacity() {
        assert!(wrap(kani::any(), kani::any(), kani::any()).is_ok());
    }

    fn check_seqlock_epoch_wrap(image: [u8; 4], use_nocas: bool) -> Result<(), RefusalCode> {
        let mut seq: SeqLockCopy<2> = SeqLockCopy::try_new()?;
        seq.version.store(MAX_VALID_EVEN_VERSION, Ordering::SeqCst);
        {
            let (mut writer, reader) = seq.split();
            if use_nocas {
                writer.try_publish_single_writer_nocas(&image)?;
            } else {
                writer.try_publish(&image)?;
            }
            let mut buf = [0u8; 4];
            let mut stamp = None;
            assert_eq!(
                reader.try_snapshot_if_newer(&mut stamp, &mut buf, 1)?,
                Some(4)
            );
            assert_eq!(stamp.map(SeqStamp::epoch), Some(1));
            assert_eq!(stamp.map(SeqStamp::version), Some(2));
            assert_eq!(buf, image);
            assert_eq!(reader.try_snapshot_if_newer(&mut stamp, &mut buf, 1)?, None);
        }
        assert_eq!(seq.epoch.load(Ordering::SeqCst), 1);
        assert_eq!(seq.version.load(Ordering::SeqCst), 2);
        assert_eq!(
            seq.words.last().map(|w| w.load(Ordering::SeqCst)),
            Some(u32::from_le_bytes(image))
        );
        Ok(())
    }

    fn check_seqlock_terminal_exhaustion(
        image: [u8; 4],
        use_nocas: bool,
    ) -> Result<(), RefusalCode> {
        let mut seq: SeqLockCopy<2> = SeqLockCopy::try_new()?;
        seq.epoch.store(u32::MAX, Ordering::SeqCst);
        seq.version
            .store(MAX_VALID_EVEN_VERSION.wrapping_sub(2), Ordering::SeqCst);
        {
            let (mut writer, reader) = seq.split();
            if use_nocas {
                writer.try_publish_single_writer_nocas(&image)?;
                assert_eq!(
                    writer.try_publish_single_writer_nocas(&[]),
                    Err(REFUSAL_RESOURCE_EXHAUSTED)
                );
            } else {
                writer.try_publish(&image)?;
                assert_eq!(writer.try_publish(&[]), Err(REFUSAL_RESOURCE_EXHAUSTED));
            }
            let mut buf = [0u8; 4];
            assert_eq!(reader.try_snapshot(&mut buf, 1)?, 4);
            assert_eq!(buf, image);
        }
        assert_eq!(seq.epoch.load(Ordering::SeqCst), u32::MAX);
        assert_eq!(seq.version.load(Ordering::SeqCst), MAX_VALID_EVEN_VERSION);
        Ok(())
    }

    fn check_seqlock_corrupt_case(case: u8) -> Result<(), RefusalCode> {
        let (ep, ver, pub_err, attempts) = match case {
            0 => (0, 3, REFUSAL_ABORTED, 2),
            1 => (0, 0xFFFF_FFFE, REFUSAL_DATA_LOSS, 1),
            _ => (1, 0, REFUSAL_DATA_LOSS, 1),
        };
        let mut seq: SeqLockCopy<2> = SeqLockCopy::try_new()?;
        seq.epoch.store(ep, Ordering::SeqCst);
        seq.version.store(ver, Ordering::SeqCst);
        let (mut writer, reader) = seq.split();
        assert_eq!(writer.try_publish(&[]), Err(pub_err));
        assert_eq!(writer.try_publish_single_writer_nocas(&[]), Err(pub_err));
        let mut buf = [0x5au8; 4];
        assert_eq!(
            reader.try_snapshot(&mut buf, attempts),
            Err(REFUSAL_ABORTED)
        );
        assert_eq!(buf, [0u8; 4]);
        Ok(())
    }

    #[cfg(test)]
    fn epoch_wrap_and_terminal(image: [u8; 4], use_nocas: bool) -> Result<(), RefusalCode> {
        check_seqlock_epoch_wrap(image, use_nocas)?;
        check_seqlock_terminal_exhaustion(image, use_nocas)?;
        for case in 0..3 {
            check_seqlock_corrupt_case(case)?;
        }
        Ok(())
    }

    #[test]
    fn seqlock_fences_incomplete_wrap_and_final_versions() -> Result<(), RefusalCode> {
        epoch_wrap_and_terminal([0, 1, 2, 3], false)?;
        epoch_wrap_and_terminal([9, 8, 7, 6], true)?;
        let mut seq: SeqLockCopy<3> = SeqLockCopy::try_new()?;
        assert_eq!(seq.max_payload_bytes(), 8);
        assert_eq!(SeqLockCopy::<3>::align_bytes(), 4);
        {
            let (mut writer, _) = seq.split();
            writer.try_publish(b"ABCDxyz")?;
        }
        assert_eq!(
            seq.words.last().map(|w| w.load(Ordering::SeqCst)),
            Some(u32::from_le_bytes(*b"xyz\0"))
        );
        {
            let (mut writer, _) = seq.split();
            writer.try_publish(b"?")?;
        }
        assert_eq!(seq.words.last().map(|w| w.load(Ordering::SeqCst)), Some(0));
        seq.words
            .first()
            .ok_or(REFUSAL_INVALID_ARGUMENT)?
            .store(9, Ordering::SeqCst);
        let mut out = [0x5a; 10];
        assert_eq!(seq.try_snapshot(&mut out, 1), Err(REFUSAL_DATA_LOSS));
        assert_eq!(out, [0; 10]);
        Ok(())
    }

    #[allow(unsafe_code)]
    #[test]
    fn seqlock_attach_nocas_and_concurrent_readers_under_miri() -> Result<(), RefusalCode> {
        #[repr(C, align(64))]
        struct RawArea([u8; 128]);
        let raw = RawArea([0u8; 128]);
        let unaligned = NonNull::from(&raw.0[4]).cast::<SeqLockCopy<9, Align64>>();
        // SAFETY: Alignment check rejects misaligned pointer before dereference.
        let bad_w = unsafe { SeqLockWriter::attach(unaligned) };
        assert_eq!(bad_w.err(), Some(REFUSAL_INVALID_ARGUMENT));
        // SAFETY: Alignment check rejects misaligned pointer before dereference.
        let bad_r = unsafe { SeqLockReader::attach(unaligned) };
        assert_eq!(bad_r.err(), Some(REFUSAL_INVALID_ARGUMENT));
        let zero_words = NonNull::from(&raw.0[0]).cast::<SeqLockCopy<0, Align64>>();
        // SAFETY: Zero-word check rejects before dereference.
        let bad_zw = unsafe { SeqLockWriter::attach(zero_words) };
        assert_eq!(bad_zw.err(), Some(REFUSAL_INVALID_ARGUMENT));
        // SAFETY: Zero-word check rejects before dereference.
        let bad_zr = unsafe { SeqLockReader::attach(zero_words) };
        assert_eq!(bad_zr.err(), Some(REFUSAL_INVALID_ARGUMENT));

        static SHARED_MAILBOX: SeqLockCopy<9, Align64> = SeqLockCopy::new();
        let ptr = NonNull::from(&SHARED_MAILBOX);
        // SAFETY: `SHARED_MAILBOX` is a `'static` aligned initialized `SeqLockCopy<9, Align64>`
        // with one writer and shareable readers.
        let mut writer = unsafe { SeqLockWriter::attach(ptr) }?;
        // SAFETY: Same `'static` initialized aligned `SeqLockCopy<9, Align64>`.
        let reader = unsafe { SeqLockReader::attach(ptr) }?;

        let mut scratch = [0xAAu8; 32];
        assert_eq!(
            reader.try_snapshot(&mut scratch, 8),
            Err(REFUSAL_FAILED_PRECONDITION)
        );
        assert_eq!(scratch, [0u8; 32]);

        let frames: [&[u8]; 4] = [
            b"A",
            b"12345",
            b"hello-nocas-frame!",
            b"0123456789abcdef0123456789abcdef",
        ];
        writer.try_publish_single_writer_nocas(frames[0])?;

        std::thread::scope(|s| {
            let pub_task = s.spawn(move || {
                for (i, frame) in frames.iter().enumerate() {
                    if i & 1 == 0 {
                        assert_eq!(writer.try_publish_single_writer_nocas(frame), Ok(()));
                    } else {
                        assert_eq!(writer.try_publish(frame), Ok(()));
                    }
                    std::thread::yield_now();
                }
            });
            let mut stamp = None;
            let mut buf = [0xCCu8; 32];
            for _ in 0..8 {
                match reader.try_snapshot_if_newer(&mut stamp, &mut buf, 2) {
                    Ok(Some(len)) => {
                        let valid = frames
                            .iter()
                            .any(|f| f.len() == len && buf.get(..len) == Some(*f));
                        assert!(valid, "torn snapshot observed: len={len}");
                        assert!(buf.get(len..).is_some_and(|t| t.iter().all(|b| *b == 0)));
                    }
                    Ok(None) => {}
                    Err(code) => {
                        assert_eq!(code, REFUSAL_ABORTED);
                        assert_eq!(buf, [0u8; 32]);
                    }
                }
                std::thread::yield_now();
            }
            assert!(pub_task.join().is_ok());
        });

        let mut final_buf = [0xFFu8; 32];
        assert_eq!(reader.try_snapshot(&mut final_buf, 1)?, 32);
        assert_eq!(&final_buf[..], frames[3]);
        Ok(())
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_seqlock_epoch_wrap() {
        assert!(check_seqlock_epoch_wrap(kani::any(), kani::any()).is_ok());
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_seqlock_terminal_exhaustion() {
        assert!(check_seqlock_terminal_exhaustion(kani::any(), kani::any()).is_ok());
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_seqlock_corrupt_and_odd_stamps() {
        let case: u8 = kani::any();
        kani::assume(case <= 2);
        assert!(check_seqlock_corrupt_case(case).is_ok());
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(10)]
    fn kani_seqlock_multiword_remainder_and_zeroing() {
        let mut seq: SeqLockCopy<3> = kani_ok!(SeqLockCopy::try_new());
        let long: [u8; 7] = kani::any();
        let short: [u8; 2] = kani::any();
        let nocas: bool = kani::any();
        let (mut writer, reader) = seq.split();
        kani_ok!(if nocas {
            writer.try_publish_single_writer_nocas(&long)
        } else {
            writer.try_publish(&long)
        });
        let mut out = [0x5Au8; 8];
        assert_eq!(kani_ok!(reader.try_snapshot(&mut out, 1)), 7);
        assert_eq!(kani_some!(out.get(..7)), long.as_slice());
        assert!(*kani_some!(out.get(7)) == 0);
        let mut small = [0x5Au8; 6];
        let err = reader.try_snapshot(&mut small, 1);
        assert!(matches!(err, Err(c) if c == REFUSAL_OUT_OF_RANGE));
        assert!(small.iter().all(|&b| b == 0));
        kani_ok!(writer.try_publish(&short));
        out.fill(0xA5);
        assert_eq!(kani_ok!(reader.try_snapshot(&mut out, 1)), 2);
        assert_eq!(kani_some!(out.get(..2)), short.as_slice());
        assert!(kani_some!(out.get(2..)).iter().all(|&b| b == 0));
        assert!(kani_some!(seq.words.last()).load(Ordering::Relaxed) == 0);
    }

    fn counter(start: u64) -> Result<(), RefusalCode> {
        let counter = PortableCounter64::new(start);
        assert_eq!(counter.try_load()?, start);
        let n = counter.try_issue_nonzero()?;
        assert_eq!(n, start.max(1));
        assert_eq!(counter.try_load()?, n.saturating_add(1));
        if n == u64::MAX {
            assert_eq!(counter.try_issue_nonzero(), Err(REFUSAL_RESOURCE_EXHAUSTED));
            assert_eq!(counter.try_issue_nonzero(), Err(REFUSAL_RESOURCE_EXHAUSTED));
        } else {
            assert_eq!(counter.try_issue_nonzero()?, n.wrapping_add(1));
        }
        Ok(())
    }

    #[test]
    fn counter_carry_exhaustion_contention_and_lockfree_readers() -> Result<(), RefusalCode> {
        for n in [0, 1, u64::from(u32::MAX), u64::MAX - 1, u64::MAX] {
            counter(n)?;
        }
        let busy = PortableCounter64::new(5);
        busy.gate.store(COUNTER_BUSY_BIT, Ordering::Relaxed);
        assert_eq!(busy.try_load(), Err(REFUSAL_ABORTED));
        assert_eq!(busy.try_issue_nonzero(), Err(REFUSAL_ABORTED));

        let shared = PortableCounter64::new(u64::from(u32::MAX));
        std::thread::scope(|s| {
            let r1 = s.spawn(|| {
                for _ in 0..8 {
                    assert_eq!(shared.try_load(), Ok(u64::from(u32::MAX)));
                }
            });
            let r2 = s.spawn(|| {
                for _ in 0..8 {
                    assert_eq!(shared.try_load(), Ok(u64::from(u32::MAX)));
                }
            });
            assert!(r1.join().is_ok());
            assert!(r2.join().is_ok());
        });
        assert_eq!(shared.gate.load(Ordering::Relaxed), 0);
        Ok(())
    }

    #[cfg(kani)]
    #[kani::proof]
    fn kani_counter64_no_wrap() {
        assert!(counter(kani::any()).is_ok());
    }
}
