// SPDX-License-Identifier: Apache-2.0
#![deny(unsafe_op_in_unsafe_fn)]

//! Wait-free `.bss`-native single-producer / single-consumer aligned slot pool (`SpscSlotPool`).
//!
//! Splits into unique [`SlotTx`] (e.g., high-priority ISR) and [`SlotRx`] (e.g., low-priority
//! processing task) endpoints with zero locks, zero CAS on the packet path, and zero
//! `O(SLOT_LEN)` wipes on the producer commit path. Consumer-side drop/release executes word-wide
//! volatile erasure outside any ISR or critical section before returning the slot index to the
//! free ring.

use crate::platform::align::{Align64, Alignment, CacheAligned};
use crate::platform::atomic::{Consumer, Producer, SpscRing};
use crate::platform::{
    REFUSAL_FAILED_PRECONDITION, REFUSAL_INTERNAL, REFUSAL_INVALID_ARGUMENT,
    REFUSAL_RESOURCE_EXHAUSTED,
};
use crate::rx_impl::RxBacking;
use crate::sync::{AtomicU32, Ordering, SyncCell};
use crate::uninit::{SlotWriter, WriteError};
use crate::{FrameLayout, PublishError, TxBacking, TxEnvelope};
use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::ops::Deref;
use up_core::platform::PowerOfTwoAlign;
use up_core::wire::{decode_framed, encode_framed, WireCodec, WireEnvelope};
use up_core::{RefusalCode, RouteSetup, UStatusCode};

#[repr(C)]
struct AlignedSlot<const SLOT_LEN: usize, A: Alignment> {
    _align: A,
    bytes: SyncCell<[u8; SLOT_LEN]>,
}

impl<const SLOT_LEN: usize, A: Alignment> AlignedSlot<SLOT_LEN, A> {
    maybe_const! {
        fn new() -> Self {
            Self {
                _align: A::MARKER,
                bytes: SyncCell::new([0u8; SLOT_LEN]),
            }
        }
    }
}

#[repr(C)]
struct PoolCore<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> {
    /// Active endpoint count (`0`, `1`, or `2`) enforcing unique `SlotTx`/`SlotRx` claims
    /// across shared [`SpscSlotPool::try_split`] calls (`0` in `.bss`).
    endpoints: AtomicU32,
    /// Number of initial `.bss`-zeroed slots handed out by `SlotTx` so far (`0..=SLOTS`).
    /// Only accessed by the unique `SlotTx` endpoint (all-zero in `.bss`).
    seeded: CacheAligned<AtomicU32, A>,
    /// Optional aborted slot index (`idx + 1`, `0` = none) retained locally by `SlotTx` so
    /// `free_ring` stays strictly single-producer (`SlotRx` only).
    stashed_free: CacheAligned<AtomicU32, A>,
    /// Published byte length (`0..=SLOT_LEN`) for each slot, written by `SlotTx` before
    /// `ready_ring` Release store and read by `SlotRx` after `ready_ring` Acquire load.
    lens: CacheAligned<[AtomicU32; SLOTS], A>,
    slots: [AlignedSlot<SLOT_LEN, A>; SLOTS],
}

#[allow(unsafe_code)]
// SAFETY: Concurrent access to `slots` is strictly partitioned by slot index through the SPSC
// `free_ring` / `ready_ring` Release/Acquire edges. Exclusive `&mut self` `split()` or an atomic
// `0 -> 2` `try_split()` claim guarantees unique `SlotTx` and `SlotRx` roles, and the `AcqRel`
// endpoint drops synchronize both endpoints' writes with any subsequent `try_split()` `Acquire`.
unsafe impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> Sync
    for PoolCore<SLOTS, SLOT_LEN, A>
{
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> PoolCore<SLOTS, SLOT_LEN, A> {
    maybe_const! {
        fn new() -> Self {
            Self {
                endpoints: AtomicU32::new(0),
                seeded: CacheAligned::new(AtomicU32::new(0)),
                stashed_free: CacheAligned::new(AtomicU32::new(0)),
                lens: CacheAligned::new(sync_array!(AtomicU32::new(0); SLOTS)),
                slots: sync_array!(AlignedSlot::new(); SLOTS),
            }
        }
    }

    // Under `cfg(kani)`, CBMC cannot efficiently resolve symbolic array indexing into
    // `[AlignedSlot<...>; SLOTS]` containing `UnsafeCell` without alias-set blowup; the bounded
    // linear scan over `0..SLOTS` produces concrete constant indices with identical semantics.
    #[cfg(not(kani))]
    fn slot_cell(&self, idx: u32) -> Option<&SyncCell<[u8; SLOT_LEN]>> {
        self.slots.get(idx as usize).map(|slot| &slot.bytes)
    }

    #[cfg(kani)]
    fn slot_cell(&self, idx: u32) -> Option<&SyncCell<[u8; SLOT_LEN]>> {
        let target = idx as usize;
        let mut i = 0usize;
        while i < SLOTS {
            if i == target {
                return self.slots.get(i).map(|slot| &slot.bytes);
            }
            i = i.wrapping_add(1);
        }
        None
    }
}

/// Wait-free `.bss`-native SPSC pool of `SLOTS` cache-line-aligned `SLOT_LEN`-byte slots.
///
/// * `SLOTS` must be a power of two in `1..2^31` (enforced at compile time in [`Self::new`]).
/// * [`Self::new`] is completely all-zero (`0 B .data` when placed in a `static` or
///   [`StaticOnce`](crate::StaticOnce)).
/// * [`Self::split`] (exclusive) and [`Self::try_split`] (shared, e.g., through
///   [`ActiveRef`](crate::platform::ActiveRef)) hand out unique non-`Clone` [`SlotTx`] and
///   [`SlotRx`] endpoints.
/// * [`SlotWrite`] implements [`TxBacking`] directly for zero-`unsafe` [`TxEnvelope`] framing and
///   also composes directly with `up_core::wire::{WireCodec, WireEnvelope}` via
///   [`SlotWrite::write_framed`] and [`SlotRead::decode_framed`].
/// * On normal commit, [`SlotTx`] never executes an `O(SLOT_LEN)` wipe; [`SlotRx`] performs
///   word-wide [`volatile_zero`](crate::platform::uninit::volatile_zero) on the consumer thread
///   before returning the slot index to `free_ring`.
/// * Dropping the pool wipes all `SLOTS` slots with word-wide volatile stores.
#[must_use]
#[repr(C)]
pub struct SpscSlotPool<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment = Align64> {
    free_ring: SpscRing<SLOTS, A>,
    ready_ring: SpscRing<SLOTS, A>,
    core: PoolCore<SLOTS, SLOT_LEN, A>,
}

/// Unique producer endpoint borrowing [`SpscSlotPool`] (`Send + !Sync + !Clone + !Copy`).
#[must_use]
pub struct SlotTx<'a, const SLOTS: usize, const SLOT_LEN: usize, A: Alignment = Align64> {
    core: &'a PoolCore<SLOTS, SLOT_LEN, A>,
    free_rx: Consumer<'a, SLOTS, A>,
    ready_tx: Producer<'a, SLOTS, A>,
    _not_sync: PhantomData<Cell<()>>,
}

/// Unique consumer endpoint borrowing [`SpscSlotPool`] (`Send + !Sync + !Clone + !Copy`).
#[must_use]
pub struct SlotRx<'a, const SLOTS: usize, const SLOT_LEN: usize, A: Alignment = Align64> {
    core: &'a PoolCore<SLOTS, SLOT_LEN, A>,
    ready_rx: Consumer<'a, SLOTS, A>,
    free_tx: Producer<'a, SLOTS, A>,
    _not_sync: PhantomData<Cell<()>>,
}

/// Exclusive write guard for one claimed slot from [`SlotTx::try_claim`].
///
/// Implements [`TxBacking`] directly (call [`Self::envelope`] to open an auto-scrubbing
/// [`TxEnvelope`]), supports direct framed serialization via [`Self::write_framed`], or call
/// [`Self::commit_notify`] / [`Self::commit`] to publish bytes to [`SlotRx`]. Dropping without
/// committing volatile-zeroes the slot and stashes it for the next `try_claim`.
#[must_use = "commit or explicitly abort the claimed slot"]
pub struct SlotWrite<'tx, 'a, const SLOTS: usize, const SLOT_LEN: usize, A: Alignment = Align64> {
    tx: &'tx mut SlotTx<'a, SLOTS, SLOT_LEN, A>,
    slot_idx: u32,
    settled: bool,
}

/// Exclusive read guard for one published slot from [`SlotRx::try_receive`] /
/// [`SlotRx::try_receive_notify`].
///
/// Implements [`RxBacking`] directly (call [`Self::pin`] for a `Send + Sync` [`crate::RxPin`])
/// and supports zero-copy framed decoding via [`Self::decode_framed`]. Dropping (or calling
/// [`Self::release`] / [`Self::release_notify`]) wipes the entire slot with word-wide volatile
/// stores on the consumer thread and returns the slot index to `free_ring`.
#[must_use = "inspect and release the received slot"]
pub struct SlotRead<'rx, 'a, const SLOTS: usize, const SLOT_LEN: usize, A: Alignment = Align64> {
    rx: &'rx mut SlotRx<'a, SLOTS, SLOT_LEN, A>,
    slot_idx: u32,
    len: usize,
    released: bool,
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> SpscSlotPool<SLOTS, SLOT_LEN, A> {
    const VALID_GEOMETRY: () = assert!(
        SLOTS.is_power_of_two() && SLOTS < (1usize << 31) && SLOT_LEN <= (u32::MAX as usize),
        "SpscSlotPool requires power-of-two SLOTS in 1..2^31 and SLOT_LEN <= u32::MAX",
    );

    maybe_const! {
        /// Construct an all-zero slot pool at compile time (resides in `.bss` with `0 B .data`).
        ///
        /// Fails to compile if `SLOTS == 0`, `!SLOTS.is_power_of_two()`, `SLOTS >= 2^31`, or
        /// `SLOT_LEN > u32::MAX`.
        ///
        /// ```compile_fail,E0080
        /// use up_binding_core::platform::SpscSlotPool;
        /// let _bad: SpscSlotPool<3, 64> = SpscSlotPool::new();
        /// ```
        pub fn new() -> Self {
            let () = Self::VALID_GEOMETRY;
            Self {
                free_ring: SpscRing::new(),
                ready_ring: SpscRing::new(),
                core: PoolCore::new(),
            }
        }
    }

    /// Fixed slot count `SLOTS`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        SLOTS
    }

    /// Fixed byte length of each slot `SLOT_LEN`.
    #[must_use]
    pub const fn slot_len(&self) -> usize {
        SLOT_LEN
    }

    /// Guaranteed per-slot byte alignment conferred by `A`.
    #[must_use]
    pub const fn align_bytes() -> usize {
        A::BYTES
    }

    /// Approximate number of published frames currently queued for [`SlotRx`].
    #[must_use]
    pub fn ready_len(&self) -> usize {
        self.ready_ring.len()
    }

    /// Split `&mut self` into unique wait-free [`SlotTx`] and [`SlotRx`] endpoints.
    ///
    /// Preserves any already-queued frames across repeated `split()` cycles without re-seeding
    /// active slots.
    pub fn split(
        &mut self,
    ) -> (
        SlotTx<'_, SLOTS, SLOT_LEN, A>,
        SlotRx<'_, SLOTS, SLOT_LEN, A>,
    ) {
        self.core.endpoints.store(2, Ordering::Relaxed);
        self.endpoints()
    }

    /// Atomically claim unique [`SlotTx`] and [`SlotRx`] endpoints from a shared `&self` pool
    /// (for example through [`ActiveRef`](crate::platform::ActiveRef) on a static
    /// [`PinnedForeignOwner`](crate::PinnedForeignOwner)).
    ///
    /// Both endpoints MUST drop before another [`Self::try_split`] call can succeed. Forgetting
    /// an endpoint permanently keeps the pool claimed.
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition`) if either endpoint is currently claimed.
    pub fn try_split(
        &self,
    ) -> Result<
        (
            SlotTx<'_, SLOTS, SLOT_LEN, A>,
            SlotRx<'_, SLOTS, SLOT_LEN, A>,
        ),
        RefusalCode,
    > {
        self.core
            .endpoints
            .compare_exchange(0, 2, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| REFUSAL_FAILED_PRECONDITION)?;
        Ok(self.endpoints())
    }

    fn endpoints(
        &self,
    ) -> (
        SlotTx<'_, SLOTS, SLOT_LEN, A>,
        SlotRx<'_, SLOTS, SLOT_LEN, A>,
    ) {
        let (free_tx, free_rx) = self.free_ring.endpoints();
        let (ready_tx, ready_rx) = self.ready_ring.endpoints();
        let core: &PoolCore<SLOTS, SLOT_LEN, A> = &self.core;
        (
            SlotTx {
                core,
                free_rx,
                ready_tx,
                _not_sync: PhantomData,
            },
            SlotRx {
                core,
                ready_rx,
                free_tx,
                _not_sync: PhantomData,
            },
        )
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> Drop
    for SlotTx<'_, SLOTS, SLOT_LEN, A>
{
    fn drop(&mut self) {
        self.core.endpoints.fetch_sub(1, Ordering::AcqRel);
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> Drop
    for SlotRx<'_, SLOTS, SLOT_LEN, A>
{
    fn drop(&mut self) {
        self.core.endpoints.fetch_sub(1, Ordering::AcqRel);
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> Default
    for SpscSlotPool<SLOTS, SLOT_LEN, A>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> Drop
    for SpscSlotPool<SLOTS, SLOT_LEN, A>
{
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        for slot in &mut self.core.slots {
            slot.bytes.with_mut(|ptr| {
                // SAFETY: `&mut self` in `Drop` guarantees exclusive access to each slot buffer.
                crate::uninit::volatile_zero(unsafe { &mut *ptr });
            });
        }
    }
}

impl<'a, const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> SlotTx<'a, SLOTS, SLOT_LEN, A> {
    /// Fixed slot count `SLOTS`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        SLOTS
    }

    /// Fixed byte length of each slot `SLOT_LEN`.
    #[must_use]
    pub const fn slot_len(&self) -> usize {
        SLOT_LEN
    }

    /// Claim one pre-zeroed, `A::BYTES`-aligned slot in `O(1)` wait-free time (zero locks, zero CAS).
    ///
    /// # Errors
    /// [`RefusalCode`] (`ResourceExhausted` when all `SLOTS` are queued or held by [`SlotRx`]).
    pub fn try_claim(&mut self) -> Result<SlotWrite<'_, 'a, SLOTS, SLOT_LEN, A>, RefusalCode> {
        let stashed = self.core.stashed_free.load(Ordering::Relaxed);
        let slot_idx = if stashed != 0 {
            self.core.stashed_free.store(0, Ordering::Relaxed);
            stashed.wrapping_sub(1)
        } else if let Some(idx) = self.free_rx.try_pop() {
            idx
        } else {
            let seeded = self.core.seeded.load(Ordering::Relaxed);
            if (seeded as usize) < SLOTS {
                self.core
                    .seeded
                    .store(seeded.wrapping_add(1), Ordering::Relaxed);
                seeded
            } else {
                return Err(REFUSAL_RESOURCE_EXHAUSTED);
            }
        };
        if (slot_idx as usize) >= SLOTS {
            return Err(REFUSAL_INTERNAL);
        }
        Ok(SlotWrite {
            tx: self,
            slot_idx,
            settled: false,
        })
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment>
    SlotWrite<'_, '_, SLOTS, SLOT_LEN, A>
{
    /// Physical slot index (`0..SLOTS`).
    #[must_use]
    pub const fn slot_index(&self) -> u32 {
        self.slot_idx
    }

    /// Fixed byte capacity `SLOT_LEN` of this claimed slot.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        SLOT_LEN
    }

    /// Base address of this claimed slot (guaranteed aligned to `A::BYTES`).
    #[must_use]
    pub fn base_addr(&self) -> usize {
        let Some(cell) = self.tx.core.slot_cell(self.slot_idx) else {
            return 0;
        };
        cell.with(|ptr| ptr.cast::<u8>().addr())
    }

    /// Borrow the claimed slot's pre-zeroed `A::BYTES`-aligned bytes exclusively.
    #[must_use]
    #[allow(unsafe_code)]
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        let Some(cell) = self.tx.core.slot_cell(self.slot_idx) else {
            return &mut [];
        };
        cell.with_mut(|ptr| {
            // SAFETY: `self` holds exclusive ownership of `slot_idx` (removed from `free_ring` /
            // `stashed_free` / `seeded` and not yet pushed to `ready_ring`) and borrows `self` mutably.
            unsafe { &mut *ptr }
        })
    }

    /// Write into this claimed slot through a typed [`SlotWriter`] closure returning
    /// `Result<R, E>` (supporting [`SlotWriter::backfill_prefix_with`] single-pass sealing).
    ///
    /// On success, zeros any unwritten tail `written..SLOT_LEN` and returns `Ok((written, ret))`.
    /// On closure error, overrun (`OutOfRange`), or unwind, written bytes are volatile-scrubbed
    /// immediately before returning.
    ///
    /// # Errors
    /// [`WriteError::Refusal`] (`OutOfRange` on overrun, `Internal` on slot mismatch) or
    /// [`WriteError::Closure`] if `fill` returns `Err`.
    #[allow(unsafe_code)]
    pub fn write_with<R, E, F>(&mut self, fill: F) -> Result<(usize, R), WriteError<E>>
    where
        F: for<'w> FnOnce(&mut SlotWriter<'w>) -> Result<R, E>,
    {
        let Some(cell) = self.tx.core.slot_cell(self.slot_idx) else {
            return Err(WriteError::Refusal(REFUSAL_INTERNAL));
        };
        cell.with_mut(|ptr| {
            // SAFETY: `self` exclusively owns `slot_idx` and `MaybeUninit<u8>` has identical
            // layout to `u8`. `SlotWriter` writes only initialized bytes (including `0u8` on
            // tail-zero and drop-scrub), preserving `[u8; SLOT_LEN]` initialization.
            let raw =
                unsafe { core::slice::from_raw_parts_mut(ptr.cast::<MaybeUninit<u8>>(), SLOT_LEN) };
            SlotWriter::write_into_uninit(raw, fill)
        })
    }

    /// Open a prefixless auto-scrubbing [`TxEnvelope`] over this claimed slot.
    ///
    /// A layout refusal aborts, volatile-zeroes, and recycles this claim automatically.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) when the requested metadata or payload cannot satisfy
    /// `setup` inside this slot.
    pub fn envelope(
        self,
        setup: &RouteSetup,
        metadata: usize,
        payload: Option<usize>,
    ) -> Result<TxEnvelope<Self>, RefusalCode> {
        TxEnvelope::open(self, setup, 0, metadata, payload).map_err(crate::CustodyRefused::abandon)
    }

    /// Encode `msg` directly into this slot using `up_core::wire::encode_framed` (`codec` +
    /// `envelope`) with zero intermediate copies, returning the total framed byte count.
    ///
    /// On any encoding or sealing refusal, volatile-zeroes the entire slot before returning.
    ///
    /// # Errors
    /// As for [`up_core::wire::encode_framed`].
    pub fn write_framed<C, E>(
        &mut self,
        codec: &C,
        envelope: &E,
        msg: &C::Message,
    ) -> Result<usize, UStatusCode>
    where
        C: WireCodec,
        E: WireEnvelope,
    {
        let buf = self.as_mut_slice();
        match encode_framed(codec, envelope, msg, buf) {
            Ok(written) => Ok(written),
            Err(status) => {
                crate::uninit::volatile_zero(buf);
                Err(status)
            }
        }
    }

    /// Copy `data` into the start of the claimed slot and return `data.len()`.
    ///
    /// # Errors
    /// [`RefusalCode`] (`ResourceExhausted`) when `data.len() > SLOT_LEN`.
    #[allow(unsafe_code)]
    pub fn write_bytes(&mut self, data: &[u8]) -> Result<usize, RefusalCode> {
        let Some(cell) = self.tx.core.slot_cell(self.slot_idx) else {
            return Err(REFUSAL_RESOURCE_EXHAUSTED);
        };
        cell.with_mut(|ptr| {
            // SAFETY: `self` holds exclusive ownership of `slot_idx` and borrows `self` mutably.
            let buf = unsafe { &mut *ptr };
            let Some(dst) = buf.get_mut(..data.len()) else {
                return Err(REFUSAL_RESOURCE_EXHAUSTED);
            };
            dst.copy_from_slice(data);
            Ok(data.len())
        })
    }

    /// Copy `data` into the claimed slot and publish it to [`SlotRx`] in one step.
    ///
    /// # Errors
    /// [`RefusalCode`] (`ResourceExhausted` when `data.len() > SLOT_LEN`; otherwise as for
    /// [`Self::commit`]).
    pub fn write_and_commit(mut self, data: &[u8]) -> Result<(), RefusalCode> {
        let written = self.write_bytes(data)?;
        self.commit(written)
    }

    /// Publish the first `written` bytes to [`SlotRx`] in `O(1)` wait-free time. The ready ring's
    /// `was_empty` is an advisory pre-publication observation for telemetry. This hint alone
    /// MUST NOT suppress a wake.
    ///
    /// If the receiver can sleep, the caller MUST unconditionally signal its latching doorbell
    /// after every successful commit, including [`Self::commit`]. The receiver must loop, arming
    /// then rechecking for frames before sleeping. Use `SeqCst` exchanges to clear the latch
    /// when arming and set it when signaling, or equivalent doorbell ordering.
    ///
    /// Executes zero `O(SLOT_LEN)` wipes on the commit path; [`SlotRx`] exposes only `&slot[..written]`
    /// and performs word-wide volatile erasure on consumer release.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `written > SLOT_LEN`, wiping and stashing the slot on
    /// drop; `Internal` on ring anomaly).
    pub fn commit_notify(self, written: usize) -> Result<bool, RefusalCode> {
        self.publish_len(written).map_err(|(code, _)| code)
    }

    fn publish_len(self, written: usize) -> Result<bool, (RefusalCode, Self)> {
        if written > SLOT_LEN {
            return Err((REFUSAL_INVALID_ARGUMENT, self));
        }
        let Ok(written_u32) = u32::try_from(written) else {
            return Err((REFUSAL_INVALID_ARGUMENT, self));
        };
        let mut claim = self;
        let Some(len_slot) = claim.tx.core.lens.get(claim.slot_idx as usize) else {
            return Err((REFUSAL_INTERNAL, claim));
        };
        len_slot.store(written_u32, Ordering::Relaxed);
        match claim.tx.ready_tx.try_push_notify(claim.slot_idx) {
            Ok(was_empty) => {
                claim.settled = true;
                Ok(was_empty)
            }
            Err(refused) => {
                let _ = refused.abandon();
                Err((REFUSAL_INTERNAL, claim))
            }
        }
    }

    /// Publish the first `written` bytes to [`SlotRx`] in `O(1)` wait-free time.
    ///
    /// # Errors
    /// As for [`Self::commit_notify`].
    pub fn commit(self, written: usize) -> Result<(), RefusalCode> {
        self.commit_notify(written).map(|_| ())
    }

    /// Explicitly abort this write, volatile-zeroing the slot and stashing it for reuse.
    pub fn abort(self) {
        drop(self);
    }
}

#[allow(unsafe_code)]
// SAFETY: A `SlotWrite` owns one stable, exclusive, initialized slot inside `&'a PoolCore` until
// `publish_len` succeeds via the `ready_ring` Release store. Any failed publication retains
// exclusive custody for `TxEnvelope` scrubbing and `SlotWrite::drop` recycling.
unsafe impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> TxBacking
    for SlotWrite<'_, '_, SLOTS, SLOT_LEN, A>
{
    type CommitCtx<'a> = ();

    unsafe fn as_uninit_mut(&mut self) -> &mut [MaybeUninit<u8>] {
        let bytes = self.as_mut_slice();
        // SAFETY: `bytes` is non-null, uniquely borrowed, aligned for `MaybeUninit<u8>` (align 1),
        // within one live allocation with `bytes.len() == SLOT_LEN <= isize::MAX`, and the
        // `TxBacking::as_uninit_mut` safety contract forbids de-initializing any byte.
        unsafe { core::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast(), bytes.len()) }
    }

    unsafe fn publish(self, layout: &FrameLayout, (): ()) -> Result<(), PublishError<Self>> {
        let Some(len) = layout
            .payload_offset()
            .checked_add(layout.payload_len().unwrap_or(0))
        else {
            return Err(PublishError::NotExposed {
                code: REFUSAL_INVALID_ARGUMENT,
                backing: self,
            });
        };
        self.publish_len(len)
            .map(|_| ())
            .map_err(|(code, backing)| PublishError::NotExposed { code, backing })
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> Drop
    for SlotWrite<'_, '_, SLOTS, SLOT_LEN, A>
{
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.settled {
            if let Some(cell) = self.tx.core.slot_cell(self.slot_idx) {
                cell.with_mut(|ptr| {
                    // SAFETY: Uncommitted `SlotWrite` still owns `slot_idx` exclusively; no `&mut` alias exists.
                    let buf = unsafe { &mut *ptr };
                    crate::uninit::volatile_zero(buf);
                });
            }
            if let Some(len_slot) = self.tx.core.lens.get(self.slot_idx as usize) {
                len_slot.store(0, Ordering::Relaxed);
            }
            self.tx
                .core
                .stashed_free
                .store(self.slot_idx.wrapping_add(1), Ordering::Relaxed);
        }
    }
}

impl<'a, const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> SlotRx<'a, SLOTS, SLOT_LEN, A> {
    /// Fixed slot count `SLOTS`.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        SLOTS
    }

    /// Fixed byte length of each slot `SLOT_LEN`.
    #[must_use]
    pub const fn slot_len(&self) -> usize {
        SLOT_LEN
    }

    /// Pop the oldest frame in `O(1)` wait-free time, or return `None` if empty. The ready ring's
    /// `was_full` is an advisory pre-publication observation for telemetry. This hint alone
    /// MUST NOT suppress a wake.
    ///
    /// Receiving keeps physical storage loaned until [`SlotRead::release`],
    /// [`SlotRead::release_notify`] or drop. If the producer can sleep, the caller MUST
    /// unconditionally signal its latching doorbell after every return. The producer must loop,
    /// arming then rechecking for free slots before sleeping (`SeqCst` or equivalent ordering).
    #[must_use]
    pub fn try_receive_notify(&mut self) -> Option<(SlotRead<'_, 'a, SLOTS, SLOT_LEN, A>, bool)> {
        let (slot_idx, was_full) = self.ready_rx.try_pop_notify()?;
        let len_slot = self.core.lens.get(slot_idx as usize)?;
        let len = (len_slot.load(Ordering::Relaxed) as usize).min(SLOT_LEN);
        Some((
            SlotRead {
                rx: self,
                slot_idx,
                len,
                released: false,
            },
            was_full,
        ))
    }

    /// Pop the oldest published frame in `O(1)` wait-free time, or `None` if empty.
    #[must_use]
    pub fn try_receive(&mut self) -> Option<SlotRead<'_, 'a, SLOTS, SLOT_LEN, A>> {
        self.try_receive_notify().map(|(read, _)| read)
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> SlotRead<'_, '_, SLOTS, SLOT_LEN, A> {
    /// Physical slot index (`0..SLOTS`).
    #[must_use]
    pub const fn slot_index(&self) -> u32 {
        self.slot_idx
    }

    /// Published byte length (`<= SLOT_LEN`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// True iff the published frame has zero bytes.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Base address of this received slot (guaranteed aligned to `A::BYTES`).
    #[must_use]
    pub fn base_addr(&self) -> usize {
        let Some(cell) = self.rx.core.slot_cell(self.slot_idx) else {
            return 0;
        };
        cell.with(|ptr| ptr.cast::<u8>().addr())
    }

    /// Borrow the published frame bytes in place (zero copy, `A::BYTES`-aligned base).
    #[must_use]
    #[allow(unsafe_code)]
    pub fn as_bytes(&self) -> &[u8] {
        let Some(cell) = self.rx.core.slot_cell(self.slot_idx) else {
            return &[];
        };
        let buf = cell.with(|ptr| {
            // SAFETY: `self` exclusively owns `slot_idx` after `ready_rx.try_pop_notify()` Acquire
            // synchronization until `release_inner()` pushes `slot_idx` back to `free_ring`.
            unsafe { &*ptr }
        });
        buf.get(..self.len).unwrap_or(&[])
    }

    /// Pin this received slot into a `Send + Sync` [`crate::RxPin`], recycling the slot on refusal.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) on geometry or alignment validation refusal.
    pub fn pin(self) -> Result<crate::RxPin<Self>, RefusalCode> {
        crate::RxPin::try_new(self).map_err(crate::CustodyRefused::abandon)
    }

    /// Verify and decode the received bytes in place using `up_core::wire::decode_framed`
    /// (`envelope` + `codec`) with zero copies.
    ///
    /// # Errors
    /// As for [`up_core::wire::decode_framed`].
    pub fn decode_framed<C, E>(
        &self,
        codec: &C,
        envelope: &E,
        out: &mut C::Message,
    ) -> Result<(), UStatusCode>
    where
        C: WireCodec,
        E: WireEnvelope,
    {
        decode_framed(codec, envelope, self.as_bytes(), out)
    }

    /// Wipe the entire slot with word-wide volatile stores and return it to [`SlotTx`]. The free
    /// ring's `was_empty` is an advisory pre-publication observation for telemetry. This hint
    /// alone MUST NOT suppress a wake.
    ///
    /// If the producer can sleep, the caller MUST unconditionally signal its latching doorbell
    /// after every slot return, including [`Self::release`] and drop. The producer must loop,
    /// arming then rechecking for free slots before sleeping. Use `SeqCst` exchanges to clear
    /// the latch when arming and set it when signaling, or equivalent doorbell ordering.
    #[must_use]
    pub fn release_notify(mut self) -> bool {
        self.release_inner()
    }

    /// Wipe the entire slot on the consumer thread and return it to [`SlotTx`].
    pub fn release(mut self) {
        let _ = self.release_inner();
    }

    #[allow(unsafe_code)]
    fn release_inner(&mut self) -> bool {
        if self.released {
            return false;
        }
        self.released = true;
        if let Some(cell) = self.rx.core.slot_cell(self.slot_idx) {
            cell.with_mut(|ptr| {
                // SAFETY: `self` holds `&mut self` (no `&[u8]` view alive) and owns `slot_idx`
                // exclusively until the `free_tx` Release store below.
                let buf = unsafe { &mut *ptr };
                crate::uninit::volatile_zero(buf);
            });
        }
        if let Some(len_slot) = self.rx.core.lens.get(self.slot_idx as usize) {
            len_slot.store(0, Ordering::Relaxed);
        }
        self.rx
            .free_tx
            .try_push_notify(self.slot_idx)
            .unwrap_or(false)
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> Deref
    for SlotRead<'_, '_, SLOTS, SLOT_LEN, A>
{
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_bytes()
    }
}

#[allow(unsafe_code)]
// SAFETY: `SlotRead` owns `slots[slot_idx]` exclusively inside the pinned `&'a PoolCore`
// (`UnsafeCell`) until drop/release, so moving `SlotRead` preserves the stable `A::BYTES`-aligned
// address and read provenance. All writers are excluded throughout every borrow, including
// views cached by `RxPin`. Only after the last view ends does `release_inner(&mut self)`
// volatile-zero this exclusively owned writable local slot, before returning it to the producer.
unsafe impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> RxBacking
    for SlotRead<'_, '_, SLOTS, SLOT_LEN, A>
{
    fn payload_align(&self) -> PowerOfTwoAlign {
        A::POWER_OF_TWO
    }

    fn payload(&self) -> Option<&[u8]> {
        Some(self.as_bytes())
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> Drop
    for SlotRead<'_, '_, SLOTS, SLOT_LEN, A>
{
    fn drop(&mut self) {
        let _ = self.release_inner();
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> fmt::Debug
    for SpscSlotPool<SLOTS, SLOT_LEN, A>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpscSlotPool")
            .field("slots", &SLOTS)
            .field("slot_len", &SLOT_LEN)
            .field("align", &A::BYTES)
            .finish_non_exhaustive()
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> fmt::Debug
    for SlotTx<'_, SLOTS, SLOT_LEN, A>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotTx")
            .field("slots", &SLOTS)
            .field("slot_len", &SLOT_LEN)
            .field("align", &A::BYTES)
            .finish_non_exhaustive()
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> fmt::Debug
    for SlotRx<'_, SLOTS, SLOT_LEN, A>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotRx")
            .field("slots", &SLOTS)
            .field("slot_len", &SLOT_LEN)
            .field("align", &A::BYTES)
            .finish_non_exhaustive()
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> fmt::Debug
    for SlotWrite<'_, '_, SLOTS, SLOT_LEN, A>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotWrite")
            .field("slot_idx", &self.slot_idx)
            .field("slot_len", &SLOT_LEN)
            .finish_non_exhaustive()
    }
}

impl<const SLOTS: usize, const SLOT_LEN: usize, A: Alignment> fmt::Debug
    for SlotRead<'_, '_, SLOTS, SLOT_LEN, A>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotRead")
            .field("slot_idx", &self.slot_idx)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

#[cfg(any(test, kani))]
mod checks {
    use super::*;
    #[cfg(test)]
    use crate::platform::align::Align32;

    #[test]
    fn pinned_slot_excludes_producer_until_full_wipe() -> Result<(), RefusalCode> {
        let mut pool = SpscSlotPool::<1, 32>::new();
        let (mut tx, mut rx) = pool.split();
        let mut write = tx.try_claim()?;
        write.as_mut_slice().fill(0xA5);
        write.commit(3)?;
        let read = rx.try_receive().ok_or(REFUSAL_INTERNAL)?;
        let pin = read.pin()?;
        assert_eq!(tx.try_claim().err(), Some(REFUSAL_RESOURCE_EXHAUSTED));
        assert_eq!(pin.payload(), Some([0xA5; 3].as_slice()));
        drop(pin);
        let mut recycled = tx.try_claim()?;
        assert_eq!(recycled.as_mut_slice(), &[0; 32]);
        Ok(())
    }

    #[cfg(test)]
    fn exercise_pool_lifecycle<const SLOT_LEN: usize, A: Alignment>(
        payload_a: [u8; 4],
        payload_b: [u8; 3],
    ) -> Result<(), RefusalCode> {
        let mut pool: SpscSlotPool<2, SLOT_LEN, A> = SpscSlotPool::new();
        assert_eq!(pool.capacity(), 2);
        assert_eq!(pool.slot_len(), SLOT_LEN);
        assert_eq!(SpscSlotPool::<2, SLOT_LEN, A>::align_bytes(), A::BYTES);
        let (mut tx, mut rx) = pool.split();
        if let Some(_unexpected) = rx.try_receive() {
            return Err(REFUSAL_INTERNAL);
        }

        let mut aborted = tx.try_claim()?;
        assert_eq!(aborted.slot_index(), 0);
        assert_eq!(aborted.base_addr() & A::BYTES.wrapping_sub(1), 0);
        aborted.as_mut_slice().fill(0xEE);
        aborted.abort();

        let mut w0 = tx.try_claim()?;
        assert_eq!(w0.slot_index(), 0);
        assert!(w0.as_mut_slice().iter().all(|b| *b == 0));
        let n0 = w0.write_bytes(&payload_a)?;
        assert!(w0.commit_notify(n0)?);

        let mut w1 = tx.try_claim()?;
        assert_eq!(w1.slot_index(), 1);
        let n1 = w1.write_bytes(&payload_b)?;
        assert!(!w1.commit_notify(n1)?);
        assert_eq!(tx.try_claim().err(), Some(REFUSAL_RESOURCE_EXHAUSTED));

        let Some((r0, was_full)) = rx.try_receive_notify() else {
            return Err(REFUSAL_INTERNAL);
        };
        assert!(was_full);
        assert_eq!(r0.slot_index(), 0);
        assert_eq!(r0.base_addr() & A::BYTES.wrapping_sub(1), 0);
        assert_eq!(r0.as_bytes(), &payload_a);
        assert!(r0.release_notify());

        let mut w2 = tx.try_claim()?;
        assert_eq!(w2.slot_index(), 0);
        assert!(w2.as_mut_slice().iter().all(|b| *b == 0));
        w2.as_mut_slice().fill(0x77);
        assert_eq!(
            w2.commit_notify(SLOT_LEN.wrapping_add(1)),
            Err(REFUSAL_INVALID_ARGUMENT)
        );

        let mut w2_retry = tx.try_claim()?;
        assert_eq!(w2_retry.slot_index(), 0);
        assert!(w2_retry.as_mut_slice().iter().all(|b| *b == 0));
        w2_retry.write_and_commit(b"ok")?;

        let Some(r1) = rx.try_receive() else {
            return Err(REFUSAL_INTERNAL);
        };
        assert_eq!(&*r1, &payload_b);
        drop(r1);
        let Some(r2) = rx.try_receive() else {
            return Err(REFUSAL_INTERNAL);
        };
        let pin = r2.pin()?;
        assert_eq!(pin.payload(), Some(b"ok".as_slice()));
        assert_eq!(pin.payload_align(), A::POWER_OF_TWO);
        drop(pin);

        let mut w3 = tx.try_claim()?;
        let (n3, sum) = w3
            .write_with(|w| -> Result<u8, RefusalCode> {
                w.put_zeros(1)?;
                w.put_slice(b"hi")?;
                w.backfill_prefix_with(1, |h, b| -> Result<u8, RefusalCode> {
                    h[0] = u8::try_from(b.len()).unwrap_or(u8::MAX);
                    Ok(h[0])
                })
                .map_err(WriteError::into_refusal)
            })
            .map_err(WriteError::into_refusal)?;
        assert_eq!(n3, 3);
        assert_eq!(sum, 2);
        w3.commit(n3)?;
        assert_eq!(
            &*rx.try_receive().ok_or(REFUSAL_INTERNAL)?,
            &[2, b'h', b'i']
        );
        if let Some(_unexpected) = rx.try_receive() {
            return Err(REFUSAL_INTERNAL);
        }
        Ok(())
    }

    #[test]
    fn slot_pool_lifecycle_alignment_and_resplit() -> Result<(), RefusalCode> {
        use crate::platform::align::Align128;
        exercise_pool_lifecycle::<16, Align32>(*b"ABCD", *b"xyz")?;

        assert_eq!(core::mem::align_of::<SpscSlotPool<2, 32, Align32>>(), 32);
        assert_eq!(core::mem::align_of::<SpscSlotPool<2, 64, Align64>>(), 64);
        assert_eq!(core::mem::align_of::<SpscSlotPool<2, 128, Align128>>(), 128);

        let mut pool: SpscSlotPool<2, 32, Align64> = SpscSlotPool::new();
        {
            let (mut tx, _rx) = pool.split();
            let mut w = tx.try_claim()?;
            let n = w.write_bytes(b"queued")?;
            w.commit(n)?;
        }
        assert_eq!(pool.ready_len(), 1);
        {
            let (mut tx, mut rx) = pool.split();
            let w = tx.try_claim()?;
            assert_eq!(w.slot_index(), 1);
            w.abort();
            let r = rx.try_receive().ok_or(REFUSAL_INTERNAL)?;
            assert_eq!(r.slot_index(), 0);
            assert_eq!(r.as_bytes(), b"queued");
            r.release();
        }
        assert_eq!(pool.ready_len(), 0);
        Ok(())
    }

    #[test]
    fn slot_pool_streams_concurrently_under_miri() {
        let mut pool: SpscSlotPool<4, 64, Align64> = SpscSlotPool::new();
        let (mut tx, mut rx) = pool.split();
        let mut wake_edges = 0u32;

        std::thread::scope(|s| {
            let producer = s.spawn(move || {
                let mut edges = 0u32;
                for seq in 0..24u32 {
                    if seq & 7 == 3 {
                        loop {
                            if let Ok(mut w) = tx.try_claim() {
                                w.as_mut_slice().fill(0xCC);
                                w.abort();
                                break;
                            }
                            std::thread::yield_now();
                        }
                    }
                    let mut w = loop {
                        match tx.try_claim() {
                            Ok(guard) => break guard,
                            Err(code) => {
                                assert_eq!(code, REFUSAL_RESOURCE_EXHAUSTED);
                                std::thread::yield_now();
                            }
                        }
                    };
                    assert_eq!(w.base_addr() & 63, 0);
                    assert!(w.as_mut_slice().iter().all(|b| *b == 0));
                    let payload = seq.to_le_bytes();
                    if let Ok(written) = w.write_bytes(&payload) {
                        if let Ok(was_empty) = w.commit_notify(written) {
                            if was_empty {
                                edges = edges.wrapping_add(1);
                            }
                        }
                    }
                }
                edges
            });

            for expected in 0..24u32 {
                let r = loop {
                    if let Some(guard) = rx.try_receive() {
                        break guard;
                    }
                    std::thread::yield_now();
                };
                assert_eq!(r.base_addr() & 63, 0);
                assert_eq!(r.as_bytes(), &expected.to_le_bytes());
                drop(r);
            }
            if let Ok(edges) = producer.join() {
                wake_edges = edges;
            }
        });
        drop(rx);
        assert!(wake_edges >= 1);
        assert_eq!(pool.ready_len(), 0);
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_spsc_slot_pool_lifecycle_fifo() {
        use crate::platform::Align4;
        let payload_a: [u8; 4] = kani::any();
        let payload_b: [u8; 4] = kani::any();
        let payload_len: usize = kani::any();
        kani::assume(payload_len <= 4);

        let mut pool: SpscSlotPool<2, 4, Align4> = SpscSlotPool::new();
        let (mut tx, mut rx) = pool.split();
        if let Some(_unexpected) = rx.try_receive() {
            assert!(false);
        };
        let mut w0 = kani_ok!(tx.try_claim());
        assert_eq!(w0.slot_index(), 0);
        assert_eq!(w0.write_bytes(&payload_a), Ok(4));
        assert_eq!(w0.commit_notify(payload_len), Ok(true));

        let mut w1 = kani_ok!(tx.try_claim());
        assert_eq!(w1.slot_index(), 1);
        assert_eq!(w1.write_bytes(&payload_b), Ok(4));
        assert_eq!(w1.commit_notify(4), Ok(false));
        assert_eq!(tx.try_claim().err(), Some(REFUSAL_RESOURCE_EXHAUSTED));

        let (r0, was_full) = kani_some!(rx.try_receive_notify());
        assert!(was_full);
        assert_eq!(r0.slot_index(), 0);
        assert_eq!(r0.as_bytes(), kani_some!(payload_a.get(..payload_len)));
        assert!(r0.release_notify());
        let r1 = kani_some!(rx.try_receive());
        assert_eq!(r1.slot_index(), 1);
        assert_eq!(r1.as_bytes(), &payload_b);
        drop(r1);
        if let Some(_unexpected) = rx.try_receive() {
            assert!(false);
        };
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_spsc_slot_pool_recycle_after_release() {
        use crate::platform::Align4;
        let first: [u8; 4] = kani::any();
        let second: [u8; 4] = kani::any();
        let third: [u8; 4] = kani::any();
        let mut pool: SpscSlotPool<2, 4, Align4> = SpscSlotPool::new();
        let (mut tx, mut rx) = pool.split();
        let w0 = kani_ok!(tx.try_claim());
        assert_eq!(w0.write_and_commit(&first), Ok(()));
        let w1 = kani_ok!(tx.try_claim());
        assert_eq!(w1.write_and_commit(&second), Ok(()));
        let r0 = kani_some!(rx.try_receive());
        assert_eq!(r0.as_bytes(), &first);
        assert!(r0.release_notify());

        let mut w2 = kani_ok!(tx.try_claim());
        assert_eq!(w2.slot_index(), 0);
        assert_eq!(w2.as_mut_slice(), &[0; 4]);
        assert_eq!(w2.write_bytes(&third), Ok(4));
        assert_eq!(w2.commit(4), Ok(()));
        let r1 = kani_some!(rx.try_receive());
        assert_eq!(r1.slot_index(), 1);
        assert_eq!(r1.as_bytes(), &second);
        drop(r1);
        let r2 = kani_some!(rx.try_receive());
        assert_eq!(r2.slot_index(), 0);
        assert_eq!(r2.as_bytes(), &third);
        drop(r2);
        if let Some(_unexpected) = rx.try_receive() {
            assert!(false);
        };
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_spsc_slot_pool_abort_stash_and_wrap() {
        use crate::platform::Align4;
        let dirty: [u8; 4] = kani::any();
        let payload: [u8; 4] = kani::any();
        let payload_len: usize = kani::any();
        kani::assume(payload_len <= 4);
        let wrap_off: u32 = kani::any();
        kani::assume(wrap_off <= 3);
        let cursor = u32::MAX.wrapping_sub(wrap_off);
        let mut pool: SpscSlotPool<2, 4, Align4> = SpscSlotPool::new();
        pool.free_ring.seed_cursor_for_wrap_check(cursor);
        pool.ready_ring.seed_cursor_for_wrap_check(cursor);
        let (mut tx, mut rx) = pool.split();
        let mut aborted = kani_ok!(tx.try_claim());
        assert_eq!(aborted.slot_index(), 0);
        assert_eq!(aborted.write_bytes(&dirty), Ok(4));
        aborted.abort();

        let mut overlen = kani_ok!(tx.try_claim());
        assert_eq!(overlen.slot_index(), 0);
        assert_eq!(overlen.as_mut_slice(), &[0; 4]);
        assert_eq!(overlen.write_bytes(&dirty), Ok(4));
        assert_eq!(overlen.commit_notify(5), Err(REFUSAL_INVALID_ARGUMENT));
        let mut w0 = kani_ok!(tx.try_claim());
        assert_eq!(w0.slot_index(), 0);
        assert_eq!(w0.as_mut_slice(), &[0; 4]);
        assert_eq!(
            w0.write_and_commit(kani_some!(payload.get(..payload_len))),
            Ok(())
        );

        let (r0, was_full) = kani_some!(rx.try_receive_notify());
        assert!(!was_full);
        assert_eq!(r0.slot_index(), 0);
        assert_eq!(&*r0, kani_some!(payload.get(..payload_len)));
        assert!(r0.release_notify());
        if let Some(_unexpected) = rx.try_receive() {
            assert!(false);
        };
        let mut w1 = kani_ok!(tx.try_claim());
        assert_eq!(w1.slot_index(), 0);
        assert_eq!(w1.as_mut_slice(), &[0; 4]);
        assert_eq!(w1.commit(0), Ok(()));
    }
}
