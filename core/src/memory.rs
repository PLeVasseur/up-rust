/********************************************************************************
 * Copyright (c) 2026 Contributors to the Eclipse Foundation
 *
 * See the NOTICE file(s) distributed with this work for additional
 * information regarding copyright ownership.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Apache License Version 2.0 which is available at
 * https://www.apache.org/licenses/LICENSE-2.0
 *
 * SPDX-License-Identifier: Apache-2.0
 ********************************************************************************/

//! Startup memory: a claim-once region, checked placement and fixed-capacity containers.
//!
//! Objects placed here are never dropped or freed, which is R38 by construction.
//! Every placement goes through one function, `StartupMemory::reserve`, that
//! checks bounds, alignment and exclusivity (R42). A refused placement destroys
//! nothing it was given: `StartupMemory::try_place` returns the value untouched,
//! and `StartupMemory::place` compiles only for types without drop glue
//! (`req~ssr-mode-init-failure~3`).
//!
//! Memory comes from a [`RegionSource`]. The core sources are a [`StartupRegion`]
//! in a `static` and caller-provided bytes ([`StartupMemory::new`]). `up-rust`
//! supplies one that leaks a fresh boxed slice per request (R15), so a `std` path
//! needs no size up front and a 48 MB route just works.

use crate::platform::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
use core::cell::UnsafeCell;
use core::fmt;
use core::mem::{align_of, size_of, MaybeUninit};
use core::ptr;

/// A refusal in initialization mode. Every variant is a small `Copy` value,
/// so a refusal cannot allocate (R3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum StartupError {
    /// The startup memory cannot satisfy the request.
    MemoryExhausted {
        /// Bytes requested, not counting alignment padding.
        requested: usize,
        /// Bytes left in the current region.
        remaining: usize,
    },
    /// An internal reservation requested a non-power-of-two alignment.
    InvalidAlignment {
        /// Alignment reported by the platform reservation.
        alignment: usize,
    },
    /// A second [`StartupRegion::claim`].
    RegionAlreadyClaimed,
    /// A placement or a new setup after [`StartupMemory::seal`], after the last
    /// setup sharing the memory ended once a transport had started, after an
    /// [`enter_runtime_all`](crate::transport::enter_runtime_all) that pulled a
    /// setup using the memory returned, or through the caller's own handle once
    /// any transport using it has entered runtime.
    ///
    /// A new setup is also refused once a seal call on its memory has begun
    /// and is ordered before the setup's start, even before that call
    /// returns. Such a refusal leaves the memory sealed: a
    /// placement or setup through any handle that is ordered after the
    /// refusal, such as a later one on the refused thread, is refused too. A
    /// refusal of a new setup through the caller's handle because a transport
    /// entered runtime seals nothing, as for a placement.
    ///
    /// A placement in progress while the memory is sealed is refused with this
    /// too when it finds that sealing has begun: it reads the sealed state, a
    /// frozen region or a closed memory. So is a placement whose request was
    /// admitted before sealing began and whose returned region, large enough
    /// for a region header, was not linked before the seal closed the memory;
    /// that region is retained, never linked, and counted by
    /// [`StartupMemory::retained_unlinked_bytes`]. A slice too small for a
    /// region header returned to a request still in progress when sealing
    /// begins is retained and counted there too, and its placement is refused
    /// with
    /// [`StartupError::MemoryExhausted`] instead. A thread refused because of
    /// sealing has observed the memory sealed: a
    /// placement or setup it begins afterwards, through any handle, is refused
    /// too. A refusal through the caller's handle because a transport entered
    /// runtime is not such an observation: the memory need not be sealed.
    RegionSealed,
    /// A fixed-capacity table is full.
    TableFull,
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MemoryExhausted {
                requested,
                remaining,
            } => write!(
                f,
                "startup memory exhausted: requested {requested} bytes, {remaining} bytes remain"
            ),
            Self::InvalidAlignment { alignment } => {
                write!(f, "invalid startup alignment: {alignment}")
            }
            Self::RegionAlreadyClaimed => f.write_str("startup region is already claimed"),
            Self::RegionSealed => f.write_str("startup memory is sealed"),
            Self::TableFull => f.write_str("fixed-capacity table is full"),
        }
    }
}

impl core::error::Error for StartupError {}

/// A refused [`StartupMemory::try_place`], holding the caller's untouched value.
///
/// The refusal destroys nothing: the value comes back exactly as it was passed,
/// so its owner keeps the disposition (`req~ssr-mode-init-failure~3`: setup
/// returns an untouched value to its owner where it has not established that
/// destroying it cannot panic or abort and finishes within setup's bound).
/// Dropping a `Refused` drops the value in the caller's code, as dropping the
/// value itself would.
#[must_use = "the refused value is still owned here; dropping this runs its destructor"]
pub struct Refused<T> {
    error: StartupError,
    value: T,
}

impl<T> Refused<T> {
    /// Why the placement was refused.
    #[must_use]
    pub fn error(&self) -> StartupError {
        self.error
    }

    /// Returns the untouched value.
    #[must_use]
    pub fn into_value(self) -> T {
        self.value
    }

    /// Returns the refusal and the untouched value.
    #[must_use]
    pub fn into_parts(self) -> (StartupError, T) {
        (self.error, self.value)
    }
}

impl<T> fmt::Debug for Refused<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The value is not required to be `Debug`; name its type instead.
        f.debug_struct("Refused")
            .field("error", &self.error)
            .field("value", &core::any::type_name::<T>())
            .finish()
    }
}

impl<T> fmt::Display for Refused<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}; the {} value was returned untouched",
            self.error,
            core::any::type_name::<T>()
        )
    }
}

/// What a [`StartupMemory`] has linked and consumed, split by what each figure
/// measures (`req~ssr-memory-computable~3`).
///
/// Every figure counts bytes inside regions linked into this memory. A region
/// obtained while a concurrent growth won the linking race is linked after it
/// and counted here as ordinary capacity. A slice that a source returned to a
/// request still in progress when the memory was sealed, and that was not
/// linked before the seal closed the memory, is not counted here: it is
/// retained and reported by [`StartupMemory::retained_unlinked_bytes`].
/// Not measured here: bytes a [`RegionSource`] keeps outside the slices it
/// returned (excess allocation capacity, allocator metadata), a returned
/// slice too small to hold a region header whose request ended while the
/// memory was unsealed (refused, never linked, and reported only in that
/// refusal, since no word holds it), and the physical footprint of the
/// backing. A source that can observe those reports them itself.
///
/// These are the memory's linked figures. Once a seal of the memory has
/// completed they no longer change; [`StartupMemory::accounting`] says which
/// reports are sure to give them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct MemoryAccounting {
    /// Linked regions.
    pub regions: usize,
    /// Logical capacity: the total length of the linked regions' slices.
    pub capacity: usize,
    /// Bytes consumed: placements, their alignment padding and SDK bookkeeping.
    pub used: usize,
    /// SDK bookkeeping inside `used`: each region header with the alignment
    /// offset before it, and the chain record after the first header with its
    /// padding.
    pub overhead: usize,
}

/// Supplies startup memory on request.
///
/// A region stays in use for the rest of the process. Returning `None` means
/// "no more memory", which [`StartupMemory`] reports as
/// [`StartupError::MemoryExhausted`]. The `&'static mut` return type is the
/// whole exclusivity proof, so implementing this trait needs no `unsafe`.
///
/// Memory safety never depends on a region being new. A region may be bytes
/// a [`StartupMemory`] issued earlier, for example through
/// [`StartupMemory::aligned_bytes`], whose exclusive borrow the caller has
/// since moved to this source, or one of several disjoint parts of one
/// allocation. The SDK relies only on the borrow: no other live borrow or
/// capability may access the returned bytes. Such re-supplied bytes count
/// again in the receiving memory's logical capacity, which is not a physical
/// footprint.
///
/// A request the memory admitted before its sealing began can reach the
/// source, run and return after a seal of that memory made on another thread
/// or interrupt context has completed, and can return after a seal made by
/// its own callback. A region returned then that the memory did not link before
/// the seal closed it is retained for the process: never linked, never placed
/// from, not reclaimed, and counted by
/// [`StartupMemory::retained_unlinked_bytes`]. No request is admitted once
/// sealing has begun.
///
/// A source admitted on the ASIL path as a startup-provisioning helper stays
/// bound to obtain declared startup backing only before the relevant
/// transition (`req~ssr-element-configurations~4`). This SDK's rule for such
/// a helper: it answers a request that reaches it after that transition only
/// from backing it obtained before, or with `None`, and states in its
/// declaration how it does so.
/// No source in this SDK is such a helper.
pub trait RegionSource: Sync {
    /// Returns a region of at least `min_len` bytes, or `None` if it has none.
    // The result is not reborrowed from `self`: each region is handed out once.
    #[allow(clippy::mut_from_ref)]
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]>;

    /// This source's declared resource and failure policy for setup's
    /// requests (`req~ssr-heap-declared~3`, `req~ssr-mode-init-failure~4`):
    /// its allocation domain, whether a request can wait or end the process,
    /// and what it retains. The default, `None`, declares nothing, so
    /// [`StartupMemory::resource_policy`] reports every fact unknown. A
    /// disclosure, never evidence; no memory-safety argument relies on it.
    fn policy(&'static self) -> Option<&'static crate::transport::ResourcePolicy> {
        None
    }
}

/// The policy of fixed startup memory, from a [`StartupRegion`] or
/// [`StartupMemory::new`], as its source states it: a request runs no caller
/// code, takes no lock (a lock-free cursor), and is refused at exhaustion;
/// nothing is ever released, so storage is retained for the process. A
/// disclosure of this crate's own source, not evidence for any configuration.
pub static FIXED_MEMORY_POLICY: crate::transport::ResourcePolicy =
    crate::transport::ResourcePolicy::undeclared(
        "up-rust-core fixed startup memory",
        "not applicable",
    )
    .with_requests(crate::transport::RequestLimits::layout_only())
    .with_exhaustion(crate::transport::Exhaustion::Refused)
    .with_acquisition(crate::transport::Waiting::Never)
    .with_release(crate::transport::ReleaseWaiting::Never)
    .with_failure(crate::transport::Failure::Never)
    .with_contexts(crate::transport::Contexts::SetupOnly)
    .with_retention(crate::transport::Retention::RetainedForever)
    .with_resizing(crate::transport::Resizing::NotSupported)
    .with_record("core/src/memory.rs: StartupMemory::reserve and RegionHeader::bump");

/// The policy reported for a custom [`RegionSource`] that declares none.
static UNDECLARED_SOURCE_POLICY: crate::transport::ResourcePolicy =
    crate::transport::ResourcePolicy::undeclared(
        "a custom RegionSource",
        "the RegionSource declares no policy; its region callback is caller code",
    );

/// Region meant to live in a `static`. Sized at build time, claimed once.
///
/// It can back a [`StartupMemory`] directly ([`Self::claim`]) or act as a
/// one-shot [`RegionSource`].
#[repr(C, align(16))]
pub struct StartupRegion<const N: usize> {
    // Safety invariant: false permits exactly one future successful CAS to true;
    // true never becomes false and denies all new accesses to bytes through self.
    claimed: AtomicBool,
    // Safety invariant: live fixed allocation; once claimed its exclusive access
    // belongs only to the returned static mutable slice, never to this wrapper.
    bytes: UnsafeCell<[MaybeUninit<u8>; N]>,
}

// SAFETY: `bytes` is reached only through the single `StartupMemory` that the
// claim flag can return, and `claim`/`region` are guarded by the atomic flag.
unsafe impl<const N: usize> Sync for StartupRegion<N> {}

impl<const N: usize> fmt::Debug for StartupRegion<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartupRegion")
            .field("len", &N)
            .field("claimed", &self.claimed.load(Ordering::Relaxed))
            .finish()
    }
}

impl<const N: usize> Default for StartupRegion<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> StartupRegion<N> {
    /// Creates an unclaimed region. Usable in a `static` initializer.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            claimed: AtomicBool::new(false),
            bytes: UnsafeCell::new([MaybeUninit::uninit(); N]),
        }
    }

    // The `claimed` flag lets exactly one caller have this borrow.
    #[allow(clippy::mut_from_ref)]
    /// # Safety-usable invariant
    /// Some is the only exclusive static borrow ever issued for this region,
    /// covering N initialized MaybeUninit elements. None grants no byte access.
    fn take(&'static self) -> Option<&'static mut [MaybeUninit<u8>]> {
        if self
            .claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        // SAFETY: the flag above lets exactly one caller reach this point, the
        // region is `'static`, and the pointer covers the whole `N`-element array.
        Some(unsafe {
            core::slice::from_raw_parts_mut(self.bytes.get().cast::<MaybeUninit<u8>>(), N)
        })
    }

    /// Claims the region. Only the first claim succeeds (exclusivity check at creation).
    ///
    /// # Errors
    /// Returns [`StartupError::RegionAlreadyClaimed`] on any later claim, and
    /// [`StartupError::MemoryExhausted`] if the region cannot hold its header.
    pub fn claim(&'static self) -> Result<StartupMemory, StartupError> {
        match self.take() {
            Some(bytes) => StartupMemory::new(bytes),
            None => Err(StartupError::RegionAlreadyClaimed),
        }
    }
}

impl<const N: usize> RegionSource for StartupRegion<N> {
    fn region(&'static self, min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
        if min_len > N {
            return None;
        }
        self.take()
    }

    /// As one-shot fixed storage: [`FIXED_MEMORY_POLICY`]. Its `region` runs no
    /// other code and takes no lock; it refuses once claimed.
    fn policy(&'static self) -> Option<&'static crate::transport::ResourcePolicy> {
        Some(&FIXED_MEMORY_POLICY)
    }
}

/// Bump state of one region, stored at the start of that region.
#[repr(C)]
struct RegionHeader {
    // Safety invariant: M-region: nonnull, with provenance for `capacity` bytes
    // in one live allocation that is never freed; capacity<=isize::MAX. This
    // header's own bytes lie in that extent, are initialized and aligned, are
    // accessed only through this header (shared reads and its atomics) and lie
    // in no range this header issues. No live capability other than this
    // header and the ranges it issued accesses any byte of the extent. Other
    // regions may lie in the same allocation, including inside a range issued
    // earlier whose capability has since been moved away.
    base: *mut MaybeUninit<u8>,
    // Safety invariant: immutable extent of the same M-region.
    capacity: usize,
    // Safety invariant: the word is a byte count, <=capacity and monotone,
    // with `FROZEN` added once a seal's sweep has frozen it. `FROZEN` is set
    // only by `fetch_or` and never cleared; the only other writer is the bump
    // compare-exchange, which expects a word without `FROZEN` and writes a
    // larger count without it, so no range is issued once the word is frozen
    // and the count never changes after that. Every nonempty range this
    // header issued lies below the count, disjoint from every other range it
    // issued and from its own bytes. This header never reissues or reclaims a
    // byte below the count. Every load decodes the word through
    // `RegionHeader::cursor`, so no arithmetic sees `FROZEN`.
    cursor: AtomicUsize,
    // Safety invariant: null (`Next::Open`), an odd word `(k << 1) | 1`
    // without provenance (`Next::Closed`, a tail closed by a seal's sweep,
    // with `k` retained bytes, `k <= MAX_RETAINED`), or a fully initialized
    // permanent header whose nonatomic fields are immutable. Its writers are
    // three compare-exchanges that each expect exactly one decoded value: a
    // link, from null, once, with Release, to a header; the close, from null
    // to `CLOSED(0)`; and a retained add, from `CLOSED(k)` to `CLOSED(k2)`
    // with `k <= k2 <= MAX_RETAINED`. So a header link is never replaced and
    // a closed word only grows; an odd word is never a header address (a
    // header's alignment is at least 2) and is never dereferenced. Every load
    // and every compare-exchange failure value is decoded by `decode_next`
    // before any use; readers use Acquire before dereference. A header is the
    // `next` of at most one header and is not reachable from itself.
    next: AtomicPtr<RegionHeader>,
}

// SAFETY: `base` is never written through this reference; `reserve` hands out
// disjoint ranges claimed by compare-exchange on `cursor`, and the other fields
// are atomics or immutable.
unsafe impl Sync for RegionHeader {}

/// The top bit of a cursor word, set by a seal's sweep to freeze the cursor.
/// No byte count has it: a cursor is at most its region's capacity, which is
/// at most `isize::MAX` (`RegionHeader.cursor` and M-region).
const FROZEN: usize = 1 << (usize::BITS - 1);

/// The largest `k` of a closed `next` word `(k << 1) | 1`, `isize::MAX`. An
/// odd word is never a header address, because a header's alignment is at
/// least 2. A retained figure that reaches it stays there: it is then a lower
/// bound, not an exact total.
const MAX_RETAINED: usize = usize::MAX >> 1;

/// A region's cursor, as [`RegionHeader::cursor`] reads it.
#[derive(Clone, Copy)]
struct Cursor {
    /// The offset from `base` of the first byte this header has not issued.
    bytes: usize,
    /// A seal's sweep has frozen the cursor: it issues no range again.
    frozen: bool,
}

/// A region's `next` link, as [`RegionHeader::next`] reads it.
#[derive(Clone, Copy)]
enum Next {
    /// No region is linked after this one, and the memory is not closed.
    Open,
    /// The region linked after this one.
    Region(ptr::NonNull<RegionHeader>),
    /// This region is the tail of a memory closed by a seal's sweep: nothing
    /// is linked after it again. `retained` bytes, at most `MAX_RETAINED`,
    /// were returned to requests still in progress at sealing and not linked.
    Closed { retained: usize },
}

/// Decodes a `RegionHeader.next` word: null, an odd closed word, or a header
/// address. The only way a `Next` is formed, for loads and for
/// compare-exchange failure values alike. Forms no reference.
fn decode_next(word: *mut RegionHeader) -> Next {
    match ptr::NonNull::new(word) {
        None => Next::Open,
        Some(_) if word.addr() & 1 != 0 => Next::Closed {
            retained: word.addr() >> 1,
        },
        Some(region) => Next::Region(region),
    }
}

/// The closed `next` word that holds `retained` bytes, clamped to
/// `MAX_RETAINED` before the shift, so it never wraps. It has no provenance
/// and is never dereferenced.
fn encode_closed(retained: usize) -> *mut RegionHeader {
    ptr::without_provenance_mut((retained.min(MAX_RETAINED) << 1) | 1)
}

/// Why [`RegionHeader::bump`] reserved nothing.
#[derive(Clone, Copy)]
enum BumpRefused {
    /// The cursor is frozen: the memory is sealed.
    Frozen,
    /// The range does not fit; the bytes left in the region.
    Full { remaining: usize },
}

impl RegionHeader {
    /// This region's cursor, loaded with Acquire and decoded. Every plain load
    /// of a cursor goes through here.
    fn cursor(&self) -> Cursor {
        let word = self.cursor.load(Ordering::Acquire);
        Cursor {
            bytes: word & !FROZEN,
            frozen: word & FROZEN != 0,
        }
    }

    /// The link after this region, loaded with Acquire and decoded. Every
    /// plain load of a `next` goes through here. A `Region` was published
    /// with Release after its header was initialized (`RegionHeader.next`),
    /// so this load synchronizes with that publication.
    fn next(&self) -> Next {
        decode_next(self.next.load(Ordering::Acquire))
    }

    /// Adds `len` bytes to the retained figure of this closed tail, whose
    /// payload was last read as `retained`. The sum saturates at
    /// `MAX_RETAINED`, so the payload only grows and never wraps. Lock-free:
    /// a failed compare-exchange reads another thread's add.
    fn retain(&self, mut retained: usize, len: usize) {
        #[cfg(test)]
        hooks::run(hooks::Point::H8);
        loop {
            let total = retained.saturating_add(len).min(MAX_RETAINED);
            if total == retained {
                // Nothing to add, or the figure is already at its cap.
                return;
            }
            // AcqRel / Acquire: no property found depends on it (finality is
            // ordered by this add, then the request's release, then an
            // Acquire read of the count); kept so no release-sequence
            // reasoning is needed on a link word.
            match self.next.compare_exchange(
                encode_closed(retained),
                encode_closed(total),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return,
                Err(word) => match decode_next(word) {
                    Next::Closed { retained: now } => retained = now,
                    // A closed word is never replaced by another kind.
                    Next::Open | Next::Region(_) => return,
                },
            }
        }
    }

    /// Writes a header at the start of `bytes` and returns it.
    /// # Safety-usable invariant
    /// Success permanently consumes the input's exclusive storage, initializes
    /// an aligned header within it and establishes M-region. Its cursor starts
    /// after that header; future bump ranges cannot overlap it. Its `next` is
    /// null. No mutable input borrow is retained or exposed independently of the
    /// header's allocator. The header's bytes are some of the input's bytes, so
    /// no other live capability may access them, and its address is that of no
    /// other header in existence (every other header's bytes are accessed by
    /// that header, so no live `&mut` input can contain them). Failure writes
    /// nothing and forms no reference; the input's bytes stay consumed.
    fn place(bytes: &'static mut [MaybeUninit<u8>]) -> Result<&'static RegionHeader, StartupError> {
        let capacity = bytes.len();
        let base = bytes.as_mut_ptr();
        let header_size = size_of::<RegionHeader>();
        let exhausted = StartupError::MemoryExhausted {
            requested: header_size,
            remaining: capacity,
        };
        let mask = align_of::<RegionHeader>().wrapping_sub(1);
        let offset = (base as usize).wrapping_neg() & mask;
        let cursor = offset.checked_add(header_size).ok_or(exhausted)?;
        if cursor > capacity {
            return Err(exhausted);
        }
        // SAFETY: `offset..cursor` is inside `bytes`, aligned for the header, and
        // exclusively ours because `bytes` was `&'static mut`.
        let slot = unsafe { &mut *base.add(offset).cast::<MaybeUninit<RegionHeader>>() };
        Ok(slot.write(RegionHeader {
            base,
            capacity,
            cursor: AtomicUsize::new(cursor),
            next: AtomicPtr::new(ptr::null_mut()),
        }))
    }

    /// Bumps the cursor for `size` bytes at `align`. `Err` says whether the
    /// cursor is frozen or the range does not fit, with the bytes left.
    /// # Safety-usable invariant
    /// Ok(p) uniquely reserves size bytes in this M-region, disjoint from every
    /// previous nonempty range this header issued and from this header's own
    /// bytes, and accessible through no other live capability. It preserves original
    /// provenance, is nonnull, and the whole range fits isize without wrapping.
    /// With nonzero power-of-two align, p has that alignment. This conditional
    /// alignment guarantee is not a requirement for safely calling the function.
    /// Bytes may be uninitialized; storage remains live forever. Zero-size
    /// reservations can share an aligned address but grant no overlapping bytes.
    /// Ok is returned only by a compare-exchange that replaced an unfrozen
    /// word, so it precedes any freeze of this cursor in its modification order.
    fn bump(&self, size: usize, align: usize) -> Result<*mut MaybeUninit<u8>, BumpRefused> {
        let mask = align.wrapping_sub(1);
        loop {
            // Acquire: a refusal through `FROZEN` reads from the freezing
            // sweep's Release, so the seal's start is ordered before it.
            let cursor = self.cursor();
            if cursor.frozen {
                return Err(BumpRefused::Frozen);
            }
            let used = cursor.bytes;
            let remaining = self.capacity.saturating_sub(used);
            let full = BumpRefused::Full { remaining };
            let addr = (self.base as usize).wrapping_add(used);
            let padding = addr.wrapping_neg() & mask;
            let Some(start) = used.checked_add(padding) else {
                return Err(full);
            };
            let Some(end) = start.checked_add(size) else {
                return Err(full);
            };
            if end > self.capacity {
                return Err(full);
            }
            // Made even when `end == used` (a zero-size range with no
            // padding): the exchange expects the unfrozen word, so it is the
            // step that refuses against a concurrent freeze. Never skip it.
            if self
                .cursor
                .compare_exchange(used, end, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                // SAFETY: `start..end` is inside the region and the compare-exchange
                // gave this caller exclusive ownership of it, because the cursor's
                // byte count never moves backward (RegionHeader.cursor: a freeze
                // adds only `FROZEN`, and this exchange expected the unfrozen
                // word `used`).
                return Ok(unsafe { self.base.add(start) });
            }
        }
    }

    /// Freezes this cursor and returns its final byte count. A cursor already
    /// read as frozen needs no write.
    fn freeze(&self) -> usize {
        // AcqRel. Release: a placement refused through `FROZEN` reads this
        // write, so the seal's start, sequenced before it, is ordered before
        // that refusal. Acquire: no property found depends on it; kept.
        self.cursor.fetch_or(FROZEN, Ordering::AcqRel) & !FROZEN
    }
}

/// The only way a region obtained during growth reaches a chain (RSR-07).
///
/// [`FreshRegion`] is a safe capability, not a raw pointer: its sole
/// constructor places the header in storage it consumes exclusively, and
/// [`FreshRegion::publish_after`] consumes it. Its field is private to this
/// module, so no other code can name the header, start a walk from it, or link
/// it twice.
mod fresh {
    use super::{decode_next, Chain, Next, RegionHeader, StartupError};
    use crate::platform::atomic::Ordering;
    use core::mem::MaybeUninit;
    use core::ptr;

    /// A region header placed in storage this value consumed, linked into no
    /// chain yet. Neither `Copy` nor `Clone`.
    pub(super) struct FreshRegion {
        // Safety invariant: a fully initialized permanent `RegionHeader` whose
        // M-region invariant holds, in storage consumed exclusively for it; its
        // `next` is null; no `Chain.first`, `Chain.current` or
        // `RegionHeader.next` holds its address; and this value is the only
        // capability that can publish it.
        header: &'static RegionHeader,
    }

    /// What [`FreshRegion::publish_after`] did.
    pub(super) enum Published {
        /// The region is linked, and the placement reserved in it before it
        /// was linked.
        Placed(*mut MaybeUninit<u8>),
        /// The region is linked, and nothing was reserved in it: none was
        /// asked for, or it did not fit.
        Linked,
        /// The region is not linked: the walk reached a tail closed by a
        /// seal's sweep. `tail` is that published, closed tail, and
        /// `retained` its payload as the failed link read it. The region's
        /// header stays unreachable and its bytes stay consumed; nothing
        /// reserved in it is returned.
        Closed {
            tail: &'static RegionHeader,
            retained: usize,
        },
    }

    impl FreshRegion {
        /// Places a header at the start of `bytes`, as `RegionHeader::place`.
        pub(super) fn place(bytes: &'static mut [MaybeUninit<u8>]) -> Result<Self, StartupError> {
            // Establishes the field invariant (R2-02: from live-capability
            // separation, not from fresh or disjoint whole allocations):
            // - TYPE FACT and AXIOM (Reference, aliasing of `&mut`): `bytes` is
            //   live for the rest of the program, so every access to its bytes
            //   must derive from it. It is an exclusive capability, not a new
            //   allocation: it may lie inside another region's extent, inside
            //   a range issued earlier whose capability was moved into it
            //   (a transferred or nested region), or beside other disjoint
            //   parts of one allocation. Nothing below relies on more.
            // - INVARIANT (RegionHeader.base, M-region): every existing header's
            //   bytes are accessed through that header for the rest of the
            //   program and no cursor ever issues them, and POSTCONDITION
            //   (`reserve`, inductively for every earlier call): each
            //   still-usable issued range is the sole live capability for its
            //   bytes. No safe API therefore yields a live `&mut` covering a
            //   header byte, so `bytes` holds no byte of an existing header or
            //   of another live capability.
            // - POSTCONDITION (`RegionHeader::place`): on success a fully
            //   initialized permanent header with null `next` lies inside
            //   `bytes`, which it consumed; its address is that of no other
            //   header in existence.
            // - LOCAL FACT: the reference is stored only in the new value.
            //   Chain.first, Chain.current and every RegionHeader.next hold
            //   addresses of headers that already exist (their invariants),
            //   so none holds this one; nothing has linked it.
            // Edge domains: an empty or short `bytes` fails in
            // `RegionHeader::place` before any write or reference; two growths
            // in flight hold two simultaneously live inputs, hence disjoint
            // bytes and distinct headers; a source that reenters this memory
            // can obtain only issued ranges, sole live capabilities it may
            // move back here as a region.
            Ok(Self {
                header: RegionHeader::place(bytes)?,
            })
        }

        /// Reserves `take`, a size and an alignment, in this region if it is
        /// given, then publishes the region after the last region reachable
        /// from `start`, consuming the capability. If the reservation was made
        /// and the region is linked directly after `start`, `chain.current`
        /// then advances from `start` to it; if it no longer holds `start`, it
        /// is left as it is.
        ///
        /// No other code can reach the header before it is published (field
        /// invariant), so the reservation depends only on the region's
        /// geometry and `take`: a region with room for it always holds it, and
        /// later placements, which bump the published cursor, start above it.
        /// The advance makes later placements start from this region, as they
        /// would after finding `start` full; without it, a later placement that
        /// fits `start`'s remainder would land there.
        ///
        /// A region obtained by a growth that lost the race to link after
        /// `start` is linked after the winner instead of being abandoned, so it
        /// stays usable capacity and is counted by every report (P04), unless
        /// a seal closed the tail first (below).
        /// Lock-free: each failed compare-exchange observes a link another
        /// thread published, or a tail a seal closed, which ends the walk.
        ///
        /// A walk that reaches a tail closed by a seal's sweep links nothing
        /// and returns `Closed`: the region was not linked before the close.
        ///
        /// # Safety-usable invariant
        /// `Placed(p)` and `Linked`: the region is linked. `Placed(p)` carries
        /// the postcondition of `RegionHeader::bump`'s `Ok(p)` for this region,
        /// a permanent M-region: a unique reservation of `size` bytes, disjoint
        /// from the header and from every range the region issues later,
        /// accessible through no other live capability, aligned to `align` when
        /// that is a nonzero power of two. `Linked` reserved nothing: `take`
        /// was `None`, or the region could not hold it. `Closed`: the region is
        /// not linked and never will be; its header is unreachable, its bytes
        /// stay consumed, and no pointer into it leaves this function. `tail`
        /// is a published header whose `next` was read closed with Acquire.
        pub(super) fn publish_after(
            self,
            start: &'static RegionHeader,
            chain: &Chain,
            take: Option<(usize, usize)>,
        ) -> Published {
            let placed = take.and_then(|(size, align)| self.header.bump(size, align).ok());
            let region = ptr::from_ref(self.header).cast_mut();
            let mut tail = start;
            loop {
                match tail.next.compare_exchange(
                    ptr::null_mut(),
                    region,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    // RegionHeader.next invariant maintained: set once, only from
                    // null, to a header that is fully initialized before this
                    // Release (field invariant above, program order; the bump
                    // above changed only its atomic cursor, keeping the cursor
                    // invariant), permanent, in bytes no other live capability
                    // accesses, and not reachable before (field invariant).
                    // Unique publication: the field is private to this module,
                    // `place` is the only constructor and each call places a
                    // distinct header, the type is neither Copy nor Clone, and
                    // `self` is consumed here. So the header gets exactly one
                    // predecessor, its own `next` is null, and no cycle forms. A
                    // `FreshRegion` that is dropped or forgotten instead is never
                    // published: its header stays unreachable and its bytes stay
                    // consumed.
                    Ok(_) => {
                        #[cfg(test)]
                        super::hooks::run(super::hooks::Point::H4);
                        let Some(placed) = placed else {
                            return Published::Linked;
                        };
                        if ptr::eq(tail, start) {
                            // Chain.current invariant maintained: the exchange
                            // succeeds only while `chain.current` holds `start`,
                            // which is then reachable from `chain.first` (that
                            // invariant), and so is the region just linked after
                            // it. The region is a fully initialized permanent
                            // M-region header, published by this Release; its
                            // bytes are header bytes, which no issued range
                            // covers (RegionHeader::place, bump).
                            let _ = chain.current.compare_exchange(
                                ptr::from_ref(start).cast_mut(),
                                region,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            );
                        }
                        return Published::Placed(placed);
                    }
                    Err(word) => match decode_next(word) {
                        Next::Region(linked) => {
                            let existing = linked.as_ptr();
                            // SAFETY:
                            // Operation: `&*existing`, a shared reference to a header.
                            // Contract: `existing` must be nonnull, aligned and point to
                            // an initialized `RegionHeader` that is live for `'static`
                            // and not mutated except through its atomics.
                            // Evidence: the compare-exchange failed, so `word` is the
                            // current value of `tail.next`, and `decode_next` gave
                            // `Region`: nonnull and even, so not a closed word. By the
                            // RegionHeader.next invariant such a word is a fully
                            // initialized permanent header published with Release,
                            // and this Acquire failure load synchronizes with it.
                            // Headers are never freed and their nonatomic fields are
                            // immutable after placement.
                            // Postcondition: `tail` advances one link; `self.header`
                            // is not reachable from it (field invariant), so the walk
                            // cannot reach the region being linked.
                            tail = unsafe { &*existing };
                        }
                        // Closed by a seal's sweep: `self` is dropped unpublished
                        // and `placed` with it.
                        Next::Closed { retained } => return Published::Closed { tail, retained },
                        // A strong compare-exchange fails only on a value other
                        // than null; retry on that word if one were read.
                        Next::Open => {}
                    },
                }
            }
        }
    }
}

/// The region list, stored in the first region.
struct Chain {
    // Safety invariant: nonnull initialized permanent M-region header. Links
    // reachable from first satisfy RegionHeader.next; Acquire precedes raw access.
    first: AtomicPtr<RegionHeader>,
    // Safety invariant: nonnull initialized permanent M-region header reachable
    // from `first`, published with Release. Its bytes are header bytes, which
    // no live issued capability covers; they may lie inside a range issued
    // earlier whose capability was moved into a source and consumed as a region.
    current: AtomicPtr<RegionHeader>,
    source: Option<&'static dyn RegionSource>,
    /// Initialization state: `SEALED` once the memory's sealing has begun,
    /// `RUNTIME` once any setup sharing this memory has entered runtime, and
    /// above them, in units of `UNIT`, the source requests in progress: each
    /// admitted by a compare-exchange that refuses on the flags and at
    /// `COUNT_MAX`, and released exactly once by its [`Admitted`] guard. Every
    /// write after construction is a read-modify-write: an admission, a
    /// release of one unit, or a `fetch_or` of one flag. A count step adds or
    /// subtracts `UNIT`, so it never changes a flag; a flag is never cleared,
    /// and setting one leaves the other as it is. So a release write here is
    /// ordered before every later Acquire read of this word, and the first
    /// `SEALED` write reads exactly the requests still in progress. No safety
    /// argument relies on this field.
    ///
    /// Each flag is first written in `setups` (`S_CLOSED`, `S_RUNTIME`) and
    /// only then here. `SEALED` is written by `Chain::seal`, after its own
    /// `S_CLOSED` write, and by a setup refused because it read `S_CLOSED`;
    /// `RUNTIME` by `StartupMemory::note_runtime_started`, after its own
    /// `S_RUNTIME` write, and by a caller-handle setup refused because it read
    /// `S_RUNTIME`.
    state: AtomicUsize,
    /// Setup recording: `S_CLOSED` once a seal call on this memory has begun
    /// (it writes `SEALED` next), `S_RUNTIME` once a transport sharing it has
    /// entered runtime, and above them, in units of `S_UNIT`, the setups
    /// recorded by `share_for_setup` whose [`SetupClaim`] has not yet ended.
    /// Every write after construction is a read-modify-write: a recording
    /// compare-exchange, which never carries into the flags, a claim's
    /// `fetch_sub` of one unit, or a `fetch_or` of one flag. So the flags are
    /// never cleared, and a release write here is ordered before every later
    /// acquiring read of this word, read-modify-writes included. `S_CLOSED` is
    /// written only by `Chain::seal` and `S_RUNTIME` only by
    /// `note_runtime_started`. No safety argument relies on this field.
    setups: AtomicUsize,
}

// SAFETY: every field is an atomic or a shared reference to a `Sync` value.
unsafe impl Sync for Chain {}

/// `Chain.state`: the memory is sealed for every handle.
const SEALED: usize = 1 << 0;
/// `Chain.state`: a transport sharing the memory has entered runtime.
const RUNTIME: usize = 1 << 1;
/// One unit of `Chain.state`'s count field, the bits above the two flags.
const UNIT: usize = 1 << 2;
/// The largest value of `Chain.state`'s count field.
const COUNT_MAX: usize = usize::MAX >> 2;

/// `Chain.setups`: a seal call on the memory has begun, so no setup is
/// recorded.
const S_CLOSED: usize = 1 << 0;
/// `Chain.setups`: a transport sharing the memory has entered runtime, so the
/// caller's handle records no setup.
const S_RUNTIME: usize = 1 << 1;
/// One recorded setup in `Chain.setups`'s count field, the bits above the two
/// flags.
const S_UNIT: usize = 1 << 2;
/// The largest value of `Chain.setups`'s count field.
const S_COUNT_MAX: usize = usize::MAX >> 2;

// Layout facts, checked on every target this crate is built for: the two
// flags of `Chain.state` lie below its count field, which can hold at least
// one unit, and so do the two distinct flags of `Chain.setups`; `Chain` is
// six words and word-aligned (the first region's bookkeeping and the first
// request of `StartupMemory::from_source` include it); a header address
// leaves its low bit clear; and `FROZEN` and `MAX_RETAINED` are the values
// their documentation states.
const _: () = {
    assert!(SEALED | RUNTIME == UNIT - 1);
    assert!((COUNT_MAX << 2) | (UNIT - 1) == usize::MAX);
    assert!(COUNT_MAX >= 1);
    assert!(S_CLOSED | S_RUNTIME == S_UNIT - 1);
    assert!((S_COUNT_MAX << 2) | (S_UNIT - 1) == usize::MAX);
    assert!(S_COUNT_MAX >= 1);
    assert!(S_CLOSED & S_RUNTIME == 0);
    assert!(size_of::<Chain>() == 6 * size_of::<usize>());
    assert!(align_of::<Chain>() == align_of::<usize>());
    assert!(align_of::<RegionHeader>() >= 2);
    assert!(FROZEN == isize::MAX as usize + 1);
    assert!(MAX_RETAINED == isize::MAX as usize);
};

/// Whether a handle is past initialization in `state`: the memory is sealed,
/// or `setup` is false (the caller's handle) and a transport using the memory
/// has entered runtime.
const fn refused(state: usize, setup: bool) -> bool {
    state & SEALED != 0 || (!setup && state & RUNTIME != 0)
}

/// One recording step on `Chain.setups`: the word with one more setup
/// recorded, or the refusal. In order: a seal call has begun (`S_CLOSED`)
/// refuses every handle; a runtime entry (`S_RUNTIME`) refuses the caller's
/// handle (`caller`); a full count refuses with `TableFull` instead of
/// carrying into the flags. A recorded word keeps both flags.
const fn record_step(setups: usize, caller: bool) -> Result<usize, StartupError> {
    if setups & S_CLOSED != 0 || (caller && setups & S_RUNTIME != 0) {
        Err(StartupError::RegionSealed)
    } else if setups >> 2 == S_COUNT_MAX {
        Err(StartupError::TableFull)
    } else {
        // Cannot wrap: the count is below `S_COUNT_MAX`.
        Ok(setups.wrapping_add(S_UNIT))
    }
}

/// Whether `old`, the `Chain.setups` value a claim's drop subtracted its unit
/// from, held exactly one recorded setup, whatever its flags: that claim was
/// the last.
const fn is_last(old: usize) -> bool {
    old >> 2 == 1
}

/// One admission step on `Chain.state`: the word with one more request in
/// progress, or the refusal. In order: a handle past initialization in that
/// word ([`refused`]) gets `RegionSealed`; a full count gets `exhausted`
/// instead of carrying into the flags. An admitted word keeps both flags.
const fn admit_step(
    state: usize,
    setup: bool,
    exhausted: StartupError,
) -> Result<usize, StartupError> {
    if refused(state, setup) {
        Err(StartupError::RegionSealed)
    } else if state >> 2 == COUNT_MAX {
        Err(exhausted)
    } else {
        // Cannot wrap: the count is below `COUNT_MAX`.
        Ok(state.wrapping_add(UNIT))
    }
}

/// One source request in progress on a memory: from its admission, the
/// compare-exchange in `StartupMemory::admit`, until the memory has finished
/// handling what the request returned. Released exactly once: by its drop
/// (`fetch_sub` of one `UNIT`, Release) on every exit, unwinding included,
/// or by [`Self::release_or_retain`], which consumes it. Private: never
/// exposed, leaked or forgotten elsewhere.
///
/// A memory that is sealed with no request in progress therefore has every
/// returned slice it does not link already counted in its retained figure:
/// each count, linking or retained add is sequenced before its request's
/// release.
struct Admitted {
    chain: &'static Chain,
}

impl Drop for Admitted {
    fn drop(&mut self) {
        // Release: everything this request did, its retained add included,
        // is ordered before an Acquire read that sees the count without it,
        // such as a `settled` read or the first `SEALED` write.
        self.chain.state.fetch_sub(UNIT, Ordering::Release);
    }
}

impl Admitted {
    /// Ends this request for a slice of `len` bytes that cannot hold a region
    /// header. If the memory is unsealed when the request is released, the
    /// slice is only reported in the placement's refusal. Otherwise the
    /// request was in progress when sealing began: the slice is added to the
    /// retained figure of the closed tail (after this call's own sweep, so a
    /// tail exists), and only then is the request released. Exactly one
    /// release either way.
    fn release_or_retain(self, len: usize) {
        let state = &self.chain.state;
        // Acquire, on this load and on a failed compare-exchange: a read of
        // `SEALED` starts a sweep, which must be ordered after every request
        // released before sealing began.
        let mut seen = state.load(Ordering::Acquire);
        while seen & SEALED == 0 {
            // Release on success: as the drop's release. Wrapping is safe to
            // write: this guard's own unit is in the count.
            match state.compare_exchange(
                seen,
                seen.wrapping_sub(UNIT),
                Ordering::Release,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    // Released here: the drop must not release again.
                    core::mem::forget(self);
                    return;
                }
                Err(now) => seen = now,
            }
        }
        let (_, tail, retained) = self.chain.sweep_to_tail();
        tail.retain(retained, len);
        // `self` drops here: the release, after the retained add.
    }
}

impl Chain {
    /// The one seal routine: the caller's [`StartupMemory::seal`], the last
    /// [`SetupClaim`] and a group return all end initialization through it.
    /// Atomics only: it runs no caller code and cannot panic. It does not
    /// short-circuit on a memory already sealed.
    ///
    /// Invariant: `S_CLOSED` is written in `setups` before `SEALED` is written
    /// in `state`, here and on every path that writes `SEALED` (the only other
    /// one is a setup refused after reading `S_CLOSED`). That makes every
    /// recorded setup happen before the memory's first `SEALED` write, and so
    /// before anything that completes sealing after it, and makes a recording
    /// attempt that happens after that write fail. A step added to sealing
    /// keeps these two writes first.
    ///
    /// After them the call sweeps the memory to its tail
    /// ([`Self::sweep_to_tail`]) and returns the figures that fixes: the
    /// memory's final linked figures, the same for every seal call. It never
    /// waits: at most `3(R + k) + k + 4` atomic operations, where `R` is the
    /// number of regions linked when its `SEALED` write ran and `k` the
    /// number of requests in progress then. Only those `k` requests can still
    /// link a region, each at most once, so only they can fail its close.
    fn seal(&self) -> MemoryAccounting {
        // AcqRel. Acquire: this call acquires every recorded setup, each a
        // release that precedes this write in `setups`. Release: a setup
        // refused after reading `S_CLOSED` acquires this write before its own
        // `SEALED` write, which can be the memory's first.
        self.setups.fetch_or(S_CLOSED, Ordering::AcqRel);
        #[cfg(test)]
        hooks::run(hooks::Point::HS3);
        // The start of sealing when it is the memory's first `SEALED` write:
        // no request is admitted after it. AcqRel. Acquire: every request
        // released before it, and all it did, is ordered before this call's
        // sweep, so only requests still in progress can fail its close.
        // Release: an Acquire reader of `SEALED` is ordered after it.
        self.state.fetch_or(SEALED, Ordering::AcqRel);
        #[cfg(test)]
        hooks::run(hooks::Point::H5);
        self.sweep_to_tail().0
    }

    /// The seal's sweep, from `first` to the tail: freezes each cursor not
    /// yet frozen, sums each region's figures from its final cursor, and
    /// closes the tail if it is open. Returns the final linked figures, the
    /// closed tail, and the tail's retained payload as this call read it.
    ///
    /// Every call performs the whole sweep, also when another call has done
    /// it: returning early would let a second sealer report before the first
    /// sweep finished. Each cursor value used is final: it comes from the
    /// freeze, or from a load that read `FROZEN`, and no bump succeeds on a
    /// frozen word. The walk visits exactly the final chain: it ends only at
    /// a closed tail, and a closed word is never linked. Called only after
    /// this thread wrote or read `SEALED` with Acquire, or read, with Acquire,
    /// a frozen cursor or a closed tail (the restart in
    /// [`Self::figures_with_sealed`]). Every freeze and close is made by this
    /// sweep, after such a write or read, and is a Release write, so either
    /// way the start of sealing is ordered before this call and only requests
    /// in progress when sealing began can fail its close. Atomics only: it
    /// runs no caller code, allocates nothing, cannot panic and never waits.
    fn sweep_to_tail(&self) -> (MemoryAccounting, &'static RegionHeader, usize) {
        let mut accounting = MemoryAccounting::default();
        let first = self.first.load(Ordering::Acquire);
        let mut next = first;
        loop {
            // SAFETY:
            // Operation: `&*next`, a shared `'static` reference to a header.
            // Contract: `next` must be nonnull, aligned and point to an
            // initialized `RegionHeader` that is live for `'static` and not
            // mutated except through its atomics.
            // Evidence: `next` is `Chain.first`'s value (Chain.first invariant:
            // a nonnull initialized permanent header, loaded with Acquire
            // above), or the pointer of a `Next::Region` that `decode_next`
            // formed from a word of some header's `next` read with Acquire (a
            // load, or the close compare-exchange's failure value). By the
            // RegionHeader.next invariant a nonnull even word is a fully
            // initialized permanent header published with Release, which that
            // Acquire read synchronizes with; a closed (odd) word is never a
            // `Region`. Headers are never freed or reissued, and their
            // nonatomic fields are immutable after placement.
            // Postcondition: only shared reads of immutable fields and atomic
            // operations follow; every link is published once to an
            // unreachable header, so the chain is acyclic and the walk ends.
            let region: &'static RegionHeader = unsafe { &*next };
            // Acquire pre-load: a cursor already frozen is final and needs no
            // write.
            let cursor = region.cursor();
            let used = if cursor.frozen {
                cursor.bytes
            } else {
                #[cfg(test)]
                hooks::run(hooks::Point::H6);
                region.freeze()
            };
            self.add_region(&mut accounting, region, ptr::eq(next, first), used);
            let mut seen = region.next();
            loop {
                match seen {
                    Next::Region(linked) => {
                        next = linked.as_ptr();
                        break;
                    }
                    Next::Closed { retained } => return (accounting, region, retained),
                    Next::Open => {
                        #[cfg(test)]
                        hooks::run(hooks::Point::H7);
                        // The close. AcqRel / Acquire. Release: a walk or
                        // helper that reads `CLOSED` is ordered after this
                        // sweep's start. Acquire on failure: the failure value
                        // can be a header, which is dereferenced next.
                        match region.next.compare_exchange(
                            ptr::null_mut(),
                            encode_closed(0),
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        ) {
                            Ok(_) => return (accounting, region, 0),
                            Err(word) => seen = decode_next(word),
                        }
                    }
                }
            }
        }
    }

    /// The linked figures with whether they are final: one Acquire load of
    /// `state`, then the sweep if it reads `SEALED`; otherwise a plain walk,
    /// which restarts as the sweep if it reads a frozen cursor or a closed
    /// tail. A restart discards the walk's partial sums and happens at most
    /// once. So a call that finds that sealing has begun returns the final
    /// linked figures with `true`; a call that finds no sign of it returns
    /// what its walk read with `false`. Shared by every figures report of a
    /// memory and of its observers.
    fn figures_with_sealed(&self) -> (MemoryAccounting, bool) {
        // Acquire: a read of `SEALED` starts a sweep, which must be ordered
        // after every request released before sealing began.
        if self.state.load(Ordering::Acquire) & SEALED != 0 {
            return (self.sweep_to_tail().0, true);
        }
        match self.walk() {
            Some(accounting) => (accounting, false),
            None => (self.sweep_to_tail().0, true),
        }
    }

    /// One walk of the chain computing every accounting figure together
    /// (RSR-06), or `None` as soon as it reads a frozen cursor or a closed
    /// tail: then sealing has begun, and its sums may not be final.
    /// Lock-free: the chain can grow behind the walk, and each extra region
    /// it passes is another thread's completed link.
    fn walk(&self) -> Option<MemoryAccounting> {
        let mut accounting = MemoryAccounting::default();
        let first = self.first.load(Ordering::Acquire);
        let mut next = first;
        loop {
            // SAFETY:
            // Operation: `&*next`, a shared reference to a header.
            // Contract: `next` must be nonnull, aligned and point to an
            // initialized `RegionHeader` that is live for `'static` and not
            // mutated except through its atomics.
            // Evidence: `next` is `Chain.first`'s value (Chain.first invariant:
            // a nonnull initialized permanent header, loaded with Acquire
            // above), or the pointer of a `Next::Region` that `decode_next`
            // formed from a header's `next` loaded with Acquire. By the
            // RegionHeader.next invariant a nonnull even word is a fully
            // initialized permanent header published with Release, which that
            // Acquire load synchronizes with; a closed (odd) word is never a
            // `Region`. Headers are never freed or reissued, and their
            // nonatomic fields are immutable after placement.
            // Postcondition: only shared reads of immutable fields and atomics
            // follow; every link is published once to an unreachable header,
            // so the chain is acyclic and the walk ends.
            let region: &RegionHeader = unsafe { &*next };
            let cursor = region.cursor();
            if cursor.frozen {
                return None;
            }
            self.add_region(&mut accounting, region, ptr::eq(next, first), cursor.bytes);
            #[cfg(test)]
            hooks::run(hooks::Point::H10);
            match region.next() {
                Next::Region(linked) => next = linked.as_ptr(),
                Next::Open => return Some(accounting),
                Next::Closed { .. } => return None,
            }
        }
    }

    /// Adds one region's figures, from one cursor read `used`.
    ///
    /// Per region the figures are related: its bookkeeping (`end - base`
    /// below) is exactly where its cursor started when the region was placed,
    /// because the header, and in the first region the chain record, were
    /// bumped before any application range; the cursor only grows and never
    /// passes the capacity (RegionHeader.cursor invariant). So overhead <=
    /// used <= capacity holds per region with the single cursor read, and
    /// saturating sums, which preserve that order, keep it for the totals.
    fn add_region(
        &self,
        accounting: &mut MemoryAccounting,
        region: &RegionHeader,
        is_first: bool,
        used: usize,
    ) {
        let base = region.base.addr();
        // The header sits at an aligned offset from `base`; the first region
        // also holds the chain record right after it.
        let end = if is_first {
            ptr::from_ref(self).addr().wrapping_add(size_of::<Chain>())
        } else {
            ptr::from_ref(region)
                .addr()
                .wrapping_add(size_of::<RegionHeader>())
        };
        accounting.regions = accounting.regions.saturating_add(1);
        accounting.capacity = accounting.capacity.saturating_add(region.capacity);
        accounting.used = accounting.used.saturating_add(used);
        accounting.overhead = accounting.overhead.saturating_add(end.wrapping_sub(base));
    }

    /// The retained figure: the tail's closed payload, or 0 while the tail is
    /// open, with whether it is settled. Loads only: no read-modify-write,
    /// caller code or panic.
    fn retained_unlinked(&self) -> RetainedUnlinked {
        // Acquire, and first: when it reads `SEALED` with no request in
        // progress, every request's release, and the retained add sequenced
        // before it, is ordered before this load, so the tail read below
        // includes every add.
        let state = self.state.load(Ordering::Acquire);
        let mut next = self.current.load(Ordering::Acquire);
        let bytes = loop {
            // SAFETY:
            // Operation: `&*next`, a shared reference to a header.
            // Contract: `next` must be nonnull, aligned and point to an
            // initialized `RegionHeader` that is live for `'static` and not
            // mutated except through its atomics.
            // Evidence: `next` is `Chain.current`'s value (Chain.current
            // invariant: a nonnull initialized permanent header reachable from
            // `first`, published with Release, loaded with Acquire above), or
            // the pointer of a `Next::Region` that `decode_next` formed from a
            // header's `next` loaded with Acquire. By the RegionHeader.next
            // invariant a nonnull even word is a fully initialized permanent
            // header published with Release, which that Acquire load
            // synchronizes with; a closed (odd) word is never a `Region`.
            // Headers are never freed or reissued, and their nonatomic fields
            // are immutable after placement.
            // Postcondition: only atomic loads follow; the chain is acyclic
            // (RegionHeader.next), so the walk ends.
            let region: &RegionHeader = unsafe { &*next };
            match region.next() {
                Next::Region(linked) => next = linked.as_ptr(),
                Next::Open => break 0,
                Next::Closed { retained } => break retained,
            }
        };
        RetainedUnlinked {
            bytes,
            settled: state & SEALED != 0 && state >> 2 == 0,
        }
    }
}

/// Handle for placing startup objects. Not `Copy`, so only `seal` can end the caller's use.
///
/// The caller's handle serves initialization only. Once any transport using
/// this memory has entered runtime, whatever other setups are still alive, it
/// is refused with `RegionSealed`: a request for memory through the caller's
/// handle is refused from the first runtime entry, and so is a new setup
/// through it; a placement that fits an existing region is refused once it is
/// ordered after that entry. A setup started before then keeps placing through
/// its own handle until it enters runtime, unless the memory is sealed first:
/// by [`Self::seal`], or by the return of an
/// [`enter_runtime_all`](crate::transport::enter_runtime_all) that pulled a setup
/// using it, whatever that setup's outcome.
///
/// # Requests in progress when the memory is sealed
///
/// A request to the memory's source is admitted by one read-modify-write on
/// the memory's state, the last step before the source is called; none is
/// admitted once sealing has begun. An admitted request is in progress from
/// that admission until this memory has finished handling it: the source
/// returned `None`, the memory linked the slice, added it to the retained
/// figure, or refused the placement with the slice in the refusal, or the
/// placement ended by unwinding. A request in progress when sealing begins
/// can still start its source call, run it, return a slice and be handled
/// after a seal call made on another thread or interrupt context has
/// returned; and its call can return, and be handled, after a seal that its
/// own source callback made. Its placement is then
/// refused, and a slice not linked before the seal closed the memory is
/// retained for the process and counted by [`Self::retained_unlinked_bytes`],
/// apart from the linked figures. A fixed memory makes no request, and
/// single-threaded use whose callbacks do not seal the memory leaves no
/// request in progress at sealing.
///
/// That retained figure is final once no request in progress at sealing is
/// still in progress, and [`RetainedUnlinked::settled`] is how this memory
/// reports that: a [`Self::retained_unlinked_bytes`] call gives `true` when
/// its read of the memory's state finds it sealed with no request in
/// progress, and no later call gives a larger figure. The
/// figure is capped at `isize::MAX`: below the cap it is exact, and a value
/// at the cap is a lower bound on the retained bytes. A request whose source
/// call never returns stays in progress, so the figure then never settles.
///
/// What each configuration does with such a request, and the memory models
/// under which these orderings are stated, are in the SDK's component
/// guidance, `docs/component-guidance/memory-and-providers.md`.
pub struct StartupMemory {
    chain: &'static Chain,
    /// A setup's own handle, from `share_for_setup`; the caller's handle otherwise.
    setup: bool,
}

/// One setup's use of a [`StartupMemory`] it shares with others.
///
/// Once some setup has entered runtime and the last claim ends, the memory is
/// sealed for every handle. The caller's handle stops earlier, at the first
/// `enter_runtime` (R2, R3): no placement and no new setup after that, so a setup
/// kept alive, or forgotten, cannot hold initialization open for it. Every setup
/// started before then is served until it enters runtime, and a setup dropped
/// before any transport started leaves the memory open. Claims are not the only
/// seal: [`StartupMemory::seal`] and a group return ([`GroupSeal`]) seal the
/// memory whatever claims are still alive.
///
/// A claim is created only by a recording that is ordered before sealing of
/// its memory began. Once sealing has begun no claim is created on that
/// memory, so its set of claims only shrinks.
pub(crate) struct SetupClaim {
    chain: &'static Chain,
}

impl fmt::Debug for SetupClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetupClaim").finish_non_exhaustive()
    }
}

impl Drop for SetupClaim {
    fn drop(&mut self) {
        // One read-modify-write gives both the count and `S_RUNTIME`. A runtime
        // entry writes `S_RUNTIME` before its own claim ends, so a last claim
        // that ends after it reads the flag. AcqRel: Release orders this
        // claim's end before the seal of a later last claim; no role is known
        // for Acquire, which is kept.
        let old = self.chain.setups.fetch_sub(S_UNIT, Ordering::AcqRel);
        if is_last(old) && old & S_RUNTIME != 0 {
            self.chain.seal();
        }
    }
}

/// One setup's node in a group return's list of memories to seal.
///
/// Each `TransportSetup` reserves exactly one, from its own startup memory,
/// and owns it exclusively until `enter_runtime_all` moves it into that
/// call's [`GroupSeal`]. A node therefore joins at most one list, once.
pub(crate) struct GroupLink {
    next: Option<&'static mut GroupLink>,
    chain: &'static Chain,
}

impl fmt::Debug for GroupLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupLink").finish_non_exhaustive()
    }
}

/// The memories one `enter_runtime_all` call has pulled a setup from, sealed
/// when this value is dropped.
///
/// The list is threaded through the setups' own [`GroupLink`]s, so building,
/// walking and sealing it allocates nothing and has no length limit. Each
/// call keeps its own value on its stack: overlapping and nested calls seal
/// only the memories of the setups each one pulled.
pub(crate) struct GroupSeal {
    head: Option<&'static mut GroupLink>,
}

impl fmt::Debug for GroupSeal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupSeal").finish_non_exhaustive()
    }
}

impl GroupSeal {
    pub(crate) const fn new() -> Self {
        Self { head: None }
    }

    /// Adds one setup's link, so this value's drop seals that setup's memory.
    pub(crate) fn add(&mut self, link: &'static mut GroupLink) {
        link.next = self.head.take();
        self.head = Some(link);
    }
}

impl Drop for GroupSeal {
    /// Seals every listed memory, once per link (a memory listed twice is
    /// sealed twice, which changes nothing). Atomics and moves only: it runs
    /// no caller code and cannot panic.
    fn drop(&mut self) {
        let mut next = self.head.take();
        while let Some(link) = next {
            link.chain.seal();
            next = link.next.take();
        }
    }
}

impl fmt::Debug for StartupMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        debug_figures(self.chain, "StartupMemory", f)
    }
}

/// The `Debug` text of a memory's handle or observer: its linked figures and
/// whether they are final (`sealed`), from one figures report, so `sealed:
/// true` always comes with the final linked figures.
fn debug_figures(chain: &Chain, name: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let (figures, sealed) = chain.figures_with_sealed();
    f.debug_struct(name)
        .field("regions", &figures.regions)
        .field("capacity", &figures.capacity)
        .field("used", &figures.used)
        .field("sealed", &sealed)
        .finish()
}

/// What `seal` reports, as input to the storage estimate (ISO 26262-6 7.4.13).
///
/// These are linked figures, as in [`MemoryAccounting`]: slices a memory
/// retains without linking them are reported apart, by
/// [`StartupMemory::retained_unlinked_bytes`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoryReport {
    /// Bytes consumed including alignment padding and headers, across all regions.
    pub used: usize,
    /// Total size of all regions.
    pub capacity: usize,
    /// Number of regions in use.
    pub regions: usize,
}

impl StartupMemory {
    pub(crate) fn identity(&self) -> *const () {
        core::ptr::from_ref(self.chain).cast()
    }

    /// Wraps caller-provided memory, such as a linker section. No further memory
    /// can be obtained; a request that does not fit is refused.
    ///
    /// The bytes may be a range another memory issued earlier, for example
    /// through [`Self::aligned_bytes`] or [`Self::bytes`], whose exclusive
    /// borrow the caller moves here: a lawful nested memory. The outer memory
    /// keeps that range permanently reserved and never reissues it; only this
    /// memory manages its interior, so ranges issued here overlap that earlier
    /// range while no two live capabilities overlap. No freshness is required
    /// of the bytes, here or of a `RegionSource`.
    ///
    /// # Errors
    /// Returns [`StartupError::MemoryExhausted`] if the bookkeeping does not fit.
    pub fn new(bytes: &'static mut [MaybeUninit<u8>]) -> Result<Self, StartupError> {
        Self::with_region(bytes, None)
    }

    /// Takes memory from `source`, in as many regions as requests need.
    ///
    /// `first_len` is the size to ask for up front; later regions are requested
    /// as needed, each large enough for its request.
    ///
    /// # Errors
    /// Returns [`StartupError::MemoryExhausted`] if the source cannot supply the
    /// first region or the bookkeeping does not fit in it.
    pub fn from_source(
        source: &'static dyn RegionSource,
        first_len: usize,
    ) -> Result<Self, StartupError> {
        let needed = first_len
            .max(size_of::<RegionHeader>().saturating_add(size_of::<Chain>()))
            .saturating_add(align_of::<RegionHeader>())
            .saturating_add(align_of::<Chain>());
        let bytes = source.region(needed).ok_or(StartupError::MemoryExhausted {
            requested: needed,
            remaining: 0,
        })?;
        Self::with_region(bytes, Some(source))
    }

    fn with_region(
        bytes: &'static mut [MaybeUninit<u8>],
        source: Option<&'static dyn RegionSource>,
    ) -> Result<Self, StartupError> {
        let capacity = bytes.len();
        let region = RegionHeader::place(bytes)?;
        let region_ptr = ptr::from_ref(region).cast_mut();
        let chain_ptr = region
            .bump(size_of::<Chain>(), align_of::<Chain>())
            .map_err(|refused| StartupError::MemoryExhausted {
                requested: size_of::<Chain>(),
                remaining: match refused {
                    BumpRefused::Full { remaining } => remaining.min(capacity),
                    // A header just placed is never frozen.
                    BumpRefused::Frozen => 0,
                },
            })?;
        // SAFETY: `bump` returned exclusive, aligned, in-bounds storage for one
        // `Chain`, valid for `'static` because the region is never reclaimed.
        let chain = unsafe { &mut *chain_ptr.cast::<MaybeUninit<Chain>>() }.write(Chain {
            first: AtomicPtr::new(region_ptr),
            current: AtomicPtr::new(region_ptr),
            source,
            state: AtomicUsize::new(0),
            setups: AtomicUsize::new(0),
        });
        Ok(Self {
            chain,
            setup: false,
        })
    }

    /// The resource and failure policy of setup's requests to this memory:
    /// [`FIXED_MEMORY_POLICY`] for fixed memory, the source's own
    /// [`RegionSource::policy`] otherwise, or a policy whose every fact is
    /// unknown when the source declares none. Runs the source's `policy`
    /// (caller code) for a source-backed memory.
    #[must_use]
    pub fn resource_policy(&self) -> &'static crate::transport::ResourcePolicy {
        match self.chain.source {
            None => &FIXED_MEMORY_POLICY,
            Some(source) => source.policy().unwrap_or(&UNDECLARED_SOURCE_POLICY),
        }
    }

    /// Whether this handle is past initialization: the memory is sealed, or this is
    /// the caller's handle and a transport using the memory has entered runtime.
    /// One Acquire load reads both flags.
    fn past_initialization(&self) -> bool {
        refused(self.chain.state.load(Ordering::Acquire), self.setup)
    }

    /// The single bounds, alignment and exclusivity check (R42), across regions.
    /// # Safety-usable invariant
    /// Ok uniquely reserves size bytes in one permanent M-region, with original
    /// provenance, nonnullness, full extent<=isize::MAX and no wrap. With a
    /// nonzero power-of-two align it is aligned accordingly. No initialized T is
    /// implied. A nonempty successful range is accessible through no other live
    /// capability: it is disjoint from every header's bytes and from every
    /// range whose capability is still live, of this or any other memory. It
    /// can overlap a range issued earlier only when that earlier range's
    /// exclusive capability was later consumed as a region of a memory, by
    /// any supported constructor: passed to [`Self::new`] (a directly nested
    /// memory), returned by a `RegionSource` as the first region of
    /// [`Self::from_source`], or returned by a source as a growth region; the
    /// new range then lies inside that region or a region nested in it. The
    /// consumed capability is no longer live and only the receiving memory's
    /// checked cursor manages that region's interior, so this is logical
    /// uniqueness among live capabilities, not disjointness from every
    /// historical range. `Ok` comes from a bump on a linked region, or from a
    /// bump made on a region obtained for this request before it was linked
    /// (`FreshRegion::publish_after`). Errors expose no new access. A region
    /// the source supplied stays linked, except (a) a slice returned to a
    /// request still in progress when the memory is sealed, and not linked
    /// before the close, which is retained and counted in the retained figure,
    /// a slice too small for a header included; and (b) a slice too small for
    /// a header whose request is released while the memory is unsealed, which
    /// is retained and reported in its refusal. The only caller code run is a
    /// custom source's `region`, which may panic or reenter this memory; a
    /// fixed memory runs none.
    ///
    /// A request to the source is made only after its admission
    /// (`Self::admit`), the last step before the call: a compare-exchange on
    /// `Chain.state` that refuses once sealing has begun or, for the caller's
    /// handle, once a transport has entered runtime. So every request is
    /// admitted before the memory's first `SEALED` write in that word's
    /// modification order, and no request is admitted after it.
    fn reserve(&self, size: usize, align: usize) -> Result<*mut MaybeUninit<u8>, StartupError> {
        let chain = self.chain;
        if self.past_initialization() {
            return Err(StartupError::RegionSealed);
        }
        #[cfg(test)]
        hooks::run(hooks::Point::H1);
        loop {
            let current_ptr = chain.current.load(Ordering::Acquire);
            // SAFETY: `current` always points to a region header placed by
            // `RegionHeader::place`, valid for `'static`.
            let current = unsafe { &*current_ptr };
            let remaining = match current.bump(size, align) {
                Ok(ptr) => {
                    #[cfg(test)]
                    hooks::run(hooks::Point::H4);
                    return Ok(ptr);
                }
                Err(BumpRefused::Frozen) => return Err(StartupError::RegionSealed),
                Err(BumpRefused::Full { remaining }) => remaining,
            };
            let refused = StartupError::MemoryExhausted {
                requested: size,
                remaining,
            };
            // A region already linked after `current` (a concurrent growth, or a
            // region linked after losing a race) is used before the source is
            // asked, so no linked capacity is skipped. The chain is finite
            // and only grows at its tail, so this walk ends.
            match current.next() {
                Next::Region(linked) => {
                    // `linked` was published with Release after initialization
                    // (RegionHeader.next invariant) and read with Acquire, so it
                    // meets Chain.current's invariant.
                    let _ = chain.current.compare_exchange(
                        current_ptr,
                        linked.as_ptr(),
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                    continue;
                }
                // A seal's sweep closed the tail: no region is linked again.
                Next::Closed { .. } => return Err(StartupError::RegionSealed),
                Next::Open => {}
            }
            #[cfg(test)]
            hooks::run(hooks::Point::H2);
            let Some(source) = chain.source else {
                return Err(refused);
            };
            // Ask for room for this request, its padding and the new header.
            let needed = size
                .checked_add(align)
                .and_then(|value| value.checked_add(size_of::<RegionHeader>()))
                .and_then(|value| value.checked_add(align_of::<RegionHeader>()))
                .ok_or(refused)?;
            // The admission, the last step before the call. From here the
            // request is in progress until `admitted` is released, on every
            // exit below, unwinding from the call included.
            let admitted = self.admit(refused)?;
            #[cfg(test)]
            hooks::run(hooks::Point::H3);
            let bytes = source.region(needed);
            #[cfg(test)]
            hooks::run(hooks::Point::H9);
            let bytes = bytes.ok_or(refused)?;
            // `RegionSource` promises at least `needed` bytes, but it is safe
            // caller code. A shorter region is still linked as usable capacity,
            // and this request is refused, so a source that keeps returning
            // short regions cannot keep setup looping (`req~ssr-mode-bounded-startup~2`).
            // A region at least `needed` long holds the placement, which is
            // reserved there before the region is linked. So a placement asks
            // the source at most once, and a growing placement lands in the
            // region returned for it.
            let len = bytes.len();
            let short = len < needed;
            let take = if short { None } else { Some((size, align)) };
            let fresh = match fresh::FreshRegion::place(bytes) {
                Ok(fresh) => fresh,
                Err(error) => {
                    // Too small for a header. An empty slice has nothing to
                    // retain; `admitted` drops with the return.
                    if len != 0 {
                        admitted.release_or_retain(len);
                    }
                    return Err(error);
                }
            };
            return match fresh.publish_after(current, chain, take) {
                fresh::Published::Placed(ptr) => Ok(ptr),
                fresh::Published::Linked => Err(refused),
                fresh::Published::Closed { tail, retained } => {
                    // The request was in progress when sealing began: the
                    // slice is retained and counted, and only then released.
                    tail.retain(retained, len);
                    drop(admitted);
                    Err(StartupError::RegionSealed)
                }
            };
        }
    }

    /// Admits one source request for a placement that needs one: a strong
    /// compare-exchange loop on `Chain.state` over [`admit_step`]. Refuses
    /// with `RegionSealed` once this handle is past initialization in that
    /// word, or with `exhausted` when the count is full, making no request.
    /// Lock-free: a failed exchange reads another admission or release, or a
    /// flag write.
    fn admit(&self, exhausted: StartupError) -> Result<Admitted, StartupError> {
        let state = &self.chain.state;
        // Acquire, on this load and on a failed compare-exchange: a refusal
        // that reads a flag is ordered after the write that set it.
        let mut seen = state.load(Ordering::Acquire);
        loop {
            let next = admit_step(seen, self.setup, exhausted)?;
            #[cfg(test)]
            hooks::run(hooks::Point::Admit);

            // AcqRel on success. Release: this admission is ordered before the
            // memory's first `SEALED` write, which reads it in the count.
            // Acquire: no property found depends on it; kept.
            match state.compare_exchange(seen, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Ok(Admitted { chain: self.chain }),
                Err(now) => seen = now,
            }
        }
    }

    /// Moves `value` into startup memory for the rest of the process. It is never dropped.
    ///
    /// Only for a `T` without drop glue: a refusal then destroys the input with
    /// no side effect, which is bounded and cannot panic. A `T` that needs
    /// dropping does not compile here (a post-monomorphization error, reported
    /// when the instantiation is built); use [`Self::try_place`], which returns
    /// a refused value untouched, so setup never runs a destructor whose
    /// behavior it has not established (`req~ssr-mode-init-failure~3`). To
    /// refuse before taking a value at all, place `MaybeUninit::<T>::uninit()`
    /// and write the value into the returned slot.
    ///
    /// ```compile_fail,E0080
    /// # use up_rust_core::memory::StartupRegion;
    /// static REGION: StartupRegion<256> = StartupRegion::new();
    /// let memory = REGION.claim().unwrap();
    /// // `String` needs dropping: a refusal here would run its destructor.
    /// let _ = memory.place(String::from("owned"));
    /// ```
    ///
    /// ```
    /// # use up_rust_core::memory::StartupRegion;
    /// static REGION: StartupRegion<256> = StartupRegion::new();
    /// let memory = REGION.claim().unwrap();
    /// while memory.bytes(1).is_ok() {} // use up the region
    /// let refused = memory.try_place(String::from("owned")).unwrap_err();
    /// assert_eq!(refused.into_value(), "owned"); // nothing was destroyed
    /// ```
    ///
    /// # Errors
    /// Returns an error when the memory is sealed or cannot hold `T`.
    /// # Safety-usable invariant
    /// As [`Self::try_place`]. On error the input, whose type has no drop glue,
    /// has been destroyed without running any code.
    pub fn place<T: 'static>(&self, value: T) -> Result<&'static mut T, StartupError> {
        const {
            assert!(
                !core::mem::needs_drop::<T>(),
                "StartupMemory::place would destroy a refused value that needs dropping; \
                 use StartupMemory::try_place, which returns it untouched"
            );
        }
        match self.try_place(value) {
            Ok(placed) => Ok(placed),
            Err(refused) => {
                let (error, value) = refused.into_parts();
                // AXIOM (std `mem::needs_drop`): when it returns false, dropping
                // a `T` has no side effect. The assertion above makes that hold
                // for every instantiation that compiles, so this destruction
                // runs no code: it is bounded and cannot panic.
                drop(value);
                Err(error)
            }
        }
    }

    /// Moves `value` into startup memory for the rest of the process, or
    /// returns it untouched with the refusal. A placed value is never dropped.
    ///
    /// The refusal runs no destructor, so it is the placement to use for a
    /// value that needs dropping: its owner keeps the disposition.
    ///
    /// # Errors
    /// [`Refused`] with [`StartupError::RegionSealed`] once this handle is past
    /// initialization, and for a placement in progress when sealing begins
    /// that finds that sealing has begun, or whose returned region, large
    /// enough for a region header, is not linked before the seal closes the
    /// memory; or
    /// [`StartupError::MemoryExhausted`] when the memory cannot hold `T`,
    /// including when the slice returned to such a placement is too small for
    /// a region header. A custom [`RegionSource`] asked for growth runs caller
    /// code; if it panics, the unwind drops `value` as any frame holding it would.
    /// # Safety-usable invariant
    /// Ok returns the sole initialized T ownership in a permanent, aligned,
    /// write-valid reservation. The input value has moved there, never copied;
    /// no other live capability covers its nonzero extent. Forgetting any owner
    /// cannot revoke this static allocation. Err returns the input unchanged
    /// and grants no new access to startup memory.
    pub fn try_place<T: 'static>(&self, value: T) -> Result<&'static mut T, Refused<T>> {
        match self.reserve_slot::<T>() {
            Ok(slot) => Ok(slot.write(value)),
            Err(error) => Err(Refused { error, value }),
        }
    }

    /// Reserves one uninitialized permanent slot for a `T`, before any value
    /// exists, so a caller can refuse before taking what it would have to dispose of.
    ///
    /// # Safety-usable invariant
    /// Ok returns the sole live capability to a permanent, aligned slot for one
    /// `T`; no other live capability covers its nonzero extent. It holds no
    /// initialized `T`. Writing a value there never drops a previous one.
    pub(crate) fn reserve_slot<T: 'static>(
        &self,
    ) -> Result<&'static mut MaybeUninit<T>, StartupError> {
        let ptr = self.reserve(size_of::<T>(), align_of::<T>())?;
        #[cfg(test)]
        placement_trace::record::<T>("place", 1, ptr);
        // SAFETY:
        // Operation: `&mut *ptr.cast::<MaybeUninit<T>>()`, a unique reference.
        // Contract: the pointer must be nonnull, aligned for `MaybeUninit<T>`,
        // dereferenceable for `size_of::<T>()` bytes in one live allocation for
        // `'static`, and no other access may alias it for that lifetime.
        // Evidence: `reserve`'s safety-usable invariant gives a unique permanent
        // reservation of exactly size_of::<T>() bytes with T's alignment (a
        // nonzero power of two), nonnull with original provenance; startup
        // memory is never reclaimed, and no other live capability may access
        // it. (It may overlap a historical range whose capability was moved
        // into a source and consumed; that capability no longer exists.)
        // `MaybeUninit<T>` has T's size and alignment (std docs) and is valid
        // for any bytes, so no initialization is required.
        Ok(unsafe { &mut *ptr.cast::<MaybeUninit<T>>() })
    }

    /// # Safety-usable invariant
    /// Ok returns exclusive static storage for exactly count MaybeUninit<T>
    /// elements, correctly aligned even for ZST/count0. Checked multiplication
    /// and M-region bounds keep byte extent<=isize::MAX in one allocation.
    /// T values need not be initialized. The mutable slice is the sole live
    /// capability to its nonzero bytes; no reservation reissues them while it
    /// is live.
    pub(crate) fn slice<T: 'static>(
        &self,
        count: usize,
    ) -> Result<&'static mut [MaybeUninit<T>], StartupError> {
        let exhausted = StartupError::MemoryExhausted {
            requested: usize::MAX,
            remaining: 0,
        };
        let bytes = size_of::<T>().checked_mul(count).ok_or(exhausted)?;
        let ptr = self.reserve(bytes, align_of::<T>())?;
        #[cfg(test)]
        placement_trace::record::<T>("slice", count, ptr);
        // SAFETY: `reserve` returned exclusive, aligned, in-bounds storage for
        // `count` elements; `MaybeUninit<T>` needs no initialization and the
        // storage lives for `'static`.
        Ok(unsafe { core::slice::from_raw_parts_mut(ptr.cast::<MaybeUninit<T>>(), count) })
    }

    /// Reserves permanently owned bytes with an explicit alignment.
    ///
    /// This checked reservation can back a caller-selected allocator or an
    /// explicitly aligned worker stack. It returns no initialized byte values.
    /// Padding is charged by the same core reservation path as typed placement.
    ///
    /// # Errors
    /// Returns `InvalidAlignment` unless alignment is a nonzero power of two,
    /// `RegionSealed` after initialization, or `MemoryExhausted` when the full
    /// aligned extent cannot be reserved. Zero count still requires alignment.
    /// # Safety-usable invariant
    /// Success supplies the sole exclusive static byte range in one allocation,
    /// with the requested power-of-two alignment and extent <= isize::MAX. No
    /// initialized objects occupy it; forgetting the slice does not reclaim it.
    /// For fixed memory created by `StartupRegion::claim` or `StartupMemory::new`,
    /// this executes no user callback, allocation or destructor, and cannot
    /// unwind: the fixed-source path uses checked arithmetic and atomics only
    /// before its already-proved pointer operations. A custom RegionSource can
    /// execute user code; this no-unwind guarantee does not extend to that path.
    pub fn aligned_bytes(
        &self,
        count: usize,
        alignment: usize,
    ) -> Result<&'static mut [MaybeUninit<u8>], StartupError> {
        if !alignment.is_power_of_two() {
            return Err(StartupError::InvalidAlignment { alignment });
        }
        let pointer = self.reserve(count, alignment)?;
        #[cfg(test)]
        placement_trace::record_bytes(count, alignment, pointer);
        // SAFETY: reserve's postcondition gives unique permanent, nonnull aligned
        // storage for count bytes in one allocation, even for count=0. Every
        // byte is a valid MaybeUninit<u8>; no initialized u8 is exposed. The
        // returned mutable slice is the only access capability for this range.
        Ok(unsafe { core::slice::from_raw_parts_mut(pointer, count) })
    }

    /// Uninitialized typed slots, for `up-rust`'s contract tests only.
    ///
    /// # Errors
    /// Returns an error when the memory is sealed or cannot hold them.
    #[doc(hidden)]
    #[cfg(up_rust_test_hooks)]
    pub fn __slice_for_tests<T: 'static>(
        &self,
        count: usize,
    ) -> Result<&'static mut [MaybeUninit<T>], StartupError> {
        self.slice::<T>(count)
    }

    /// Reserves and initializes this setup's [`GroupLink`] on this memory.
    ///
    /// A reservation like the setup's other slots: on a source-backed memory
    /// that must grow, it runs the source's `region` (caller code), which may
    /// reenter this memory or panic; a fixed memory runs no caller code. An
    /// error initializes nothing, and a region the source supplied stays
    /// linked, as for any placement.
    ///
    /// # Errors
    /// As any placement: [`StartupError::RegionSealed`] or
    /// [`StartupError::MemoryExhausted`].
    pub(crate) fn reserve_group_link(&self) -> Result<&'static mut GroupLink, StartupError> {
        Ok(self.reserve_slot::<GroupLink>()?.write(GroupLink {
            next: None,
            chain: self.chain,
        }))
    }

    /// Records that a transport sharing this memory entered runtime, so it is
    /// sealed when the last setup still using it ends, and the caller's handle
    /// starts no setup from then on.
    pub(crate) fn note_runtime_started(&self) {
        // `S_RUNTIME` first, so a caller-handle recording either precedes it in
        // `setups` or is refused. AcqRel. Acquire: the entry acquires every
        // caller-handle recording before its `RUNTIME` write, which can be the
        // memory's first. Release: a setup refused after reading `S_RUNTIME`
        // acquires this write before its own `RUNTIME` write.
        self.chain.setups.fetch_or(S_RUNTIME, Ordering::AcqRel);
        #[cfg(test)]
        hooks::run(hooks::Point::HS4);
        self.chain.state.fetch_or(RUNTIME, Ordering::AcqRel);
    }

    /// A second handle on the same memory, kept by the setup that places into it,
    /// with the claim that seals the memory after the last such setup ends.
    ///
    /// Starting a setup is initialization: it is refused wherever a placement
    /// through `self` is, and also once a seal call on the memory has begun or,
    /// on the caller's handle, a transport using it has entered runtime, when
    /// that is ordered before this call, even if the seal call has not yet
    /// returned. A setup that is not refused is recorded, by one
    /// compare-exchange, before sealing of the memory begins, and so before any
    /// seal completes. A refusal because a seal has begun leaves the memory
    /// sealed: every later placement or setup through any handle that is
    /// ordered after the refusal is refused too. A caller-handle refusal because
    /// of a runtime entry seals nothing, and setup handles already shared keep
    /// placing. The caller's handle can also seal memory early: `seal` takes
    /// `self`.
    ///
    /// # Errors
    /// [`StartupError::RegionSealed`] in the cases above.
    /// [`StartupError::TableFull`] when the memory already records as many
    /// live setups as its count can hold (`usize::MAX >> 2`), which no memory
    /// reaches in practice; nothing is recorded or changed.
    pub(crate) fn share_for_setup(&self) -> Result<(StartupMemory, SetupClaim), StartupError> {
        // Acquire: a refusal here is ordered after the flag write it read.
        if self.past_initialization() {
            return Err(StartupError::RegionSealed);
        }
        #[cfg(test)]
        hooks::run(hooks::Point::HS1);
        let setups = &self.chain.setups;
        // Acquire, on this load and on a failed compare-exchange: when the value
        // read has `S_CLOSED`, the `SEALED` write below can be the memory's
        // first, and this thread then acquires every recorded setup before it.
        let mut seen = setups.load(Ordering::Acquire);
        loop {
            let next = match record_step(seen, !self.setup) {
                Ok(next) => next,
                Err(StartupError::RegionSealed) if seen & S_CLOSED != 0 => {
                    // Write the flag the sealer is about to write, so the
                    // refusal is ordered after the memory's first `SEALED`
                    // write. This write never sweeps: a seal it starts is
                    // completed by the sealer's own sweep, which follows its
                    // `SEALED` write. AcqRel. Acquire, in two roles: the
                    // refusal is ordered after that first write; and when this
                    // write is itself the first, the start of sealing, every
                    // request released before it is ordered before it and the
                    // count it reads holds exactly the requests still in
                    // progress, as at the sealer's own `SEALED` write.
                    // Release: when this write is the first, a later Acquire
                    // reader of `SEALED` is ordered after it.
                    self.chain.state.fetch_or(SEALED, Ordering::AcqRel);
                    return Err(StartupError::RegionSealed);
                }
                Err(StartupError::RegionSealed) => {
                    // The same for a runtime entry, which is about to write
                    // `RUNTIME`; the same orderings, for its first write.
                    self.chain.state.fetch_or(RUNTIME, Ordering::AcqRel);
                    return Err(StartupError::RegionSealed);
                }
                Err(error) => return Err(error),
            };
            #[cfg(test)]
            hooks::run(hooks::Point::HS2);
            // The recording. Strong, so it fails only when `setups` changed.
            // Release: this recording is ordered before every later Acquire
            // read-modify-write or read of `setups`, the seal's `S_CLOSED`
            // write and a refused setup's read of `S_CLOSED` among them. No role
            // is known for Acquire on success, which is kept.
            match setups.compare_exchange(seen, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(current) => seen = current,
            }
        }
        Ok((
            StartupMemory {
                chain: self.chain,
                setup: true,
            },
            SetupClaim { chain: self.chain },
        ))
    }

    /// Reserves uninitialized bytes, for example one startup slot.
    ///
    /// # Errors
    /// Returns an error when the memory is sealed or cannot hold `count` bytes.
    /// # Safety-usable invariant
    /// Exactly `slice::<u8>(count)`'s exclusive static one-allocation storage;
    /// elements are valid `MaybeUninit<u8>`, not necessarily initialized u8.
    pub fn bytes(&self, count: usize) -> Result<&'static mut [MaybeUninit<u8>], StartupError> {
        self.slice::<u8>(count)
    }

    /// Reserves a fixed-capacity vector.
    ///
    /// # Errors
    /// Returns an error if the memory cannot hold `capacity` elements.
    /// # Safety-usable invariant
    /// Success creates exclusive typed static backing with capacity elements,
    /// an empty initialized prefix, and FixedVec's field invariants established.
    pub fn fixed_vec<T: 'static>(&self, capacity: usize) -> Result<FixedVec<T>, StartupError> {
        Ok(FixedVec {
            slots: self.slice::<T>(capacity)?,
            len: 0,
        })
    }

    /// The linked regions' logical capacity, consumption and SDK bookkeeping,
    /// each named by what it measures. Uses atomics only: no allocation,
    /// callback or panic. Usable at any time, including after runtime started.
    ///
    /// All four figures come from one traversal, so `overhead <= used <=
    /// capacity` holds for every result, also while other handles place or
    /// grow concurrently. Under concurrency the result is not a snapshot of one
    /// instant: each region's consumption is read once as the walk passes it,
    /// and a region linked after the walk passed the tail is in no figure.
    ///
    /// A call that finds that sealing has begun (it reads the sealed state, a
    /// frozen cursor or a closed tail) returns the memory's final linked
    /// figures, the same that every seal of the memory reports: it completes
    /// the seal's sweep itself, freezing cursors and closing the tail where a
    /// seal call has not yet, so it may write those atomics. A call ordered
    /// after a seal call's return also gives those figures: it finds every
    /// cursor frozen and the tail closed, so it only reads them. A call that
    /// finds no sign of sealing can return figures from before the seal
    /// completed, even after a seal call returned on another thread, unless
    /// that return is ordered before the call. A refusal with
    /// [`StartupError::RegionSealed`] through the caller's handle because a
    /// transport entered runtime is no sign of sealing. Bytes retained and not
    /// linked are not counted here: see [`Self::retained_unlinked_bytes`].
    #[must_use]
    pub fn accounting(&self) -> MemoryAccounting {
        self.chain.figures_with_sealed().0
    }

    /// Bytes retained for the process, never linked, never placed from:
    /// slices that a memory source returned to a request that was still in
    /// progress when the memory was sealed, and that were not linked before
    /// its close. A request is in progress until this memory has linked the
    /// slice, added it here, or refused the placement with the slice in the
    /// refusal. Slices too small to hold a region header are included.
    ///
    /// The figure is not part of [`MemoryAccounting`] or [`MemoryReport`],
    /// and it is not the physical footprint of the backing. It is 0 until
    /// sealing has begun, and can grow after a seal returns, while requests
    /// in progress at sealing are still being handled. `settled` reports
    /// that none is: it is true once this call's Acquire read of the
    /// memory's state finds it sealed with no request in progress, and then
    /// the figure is final: no later call returns a larger value. It is
    /// exact below `isize::MAX`; it saturates there, and a value of
    /// `isize::MAX` means at least that many bytes. A request whose source
    /// call never returns stays in progress, so the figure then never
    /// settles. Each call is a sample: successive calls on one thread never
    /// decrease. `settled` does not say that a seal's sweep has finished or
    /// that writes to placed storage are done. Loads only: no allocation,
    /// callback or panic.
    #[must_use]
    pub fn retained_unlinked_bytes(&self) -> RetainedUnlinked {
        self.chain.retained_unlinked()
    }

    /// A read-only view of this memory's figures that stays usable after
    /// [`Self::seal`] consumes the handle. It can neither place nor seal, so
    /// it holds nothing open.
    #[must_use]
    pub fn observer(&self) -> MemoryObserver {
        MemoryObserver { chain: self.chain }
    }

    /// Ends initialization for this memory and reports consumption. Afterward no
    /// handle the caller can reach exists, and any setup still alive gets
    /// [`StartupError::RegionSealed`].
    ///
    /// A memory shared with setups is sealed anyway once the last of them has
    /// entered runtime, or when an
    /// [`enter_runtime_all`](crate::transport::enter_runtime_all) that pulled one of
    /// them returns; call this for a memory no setup uses, or to end placement
    /// earlier and take the storage report.
    ///
    /// The report is the memory's final linked figures, fixed when this call
    /// returns: the same that every other seal of the memory reports, and
    /// that every later [`Self::accounting`] ordered after this return
    /// gives. Slices retained and not linked are reported apart, by
    /// [`MemoryObserver::retained_unlinked_bytes`] on an observer taken
    /// before this call.
    #[must_use]
    pub fn seal(self) -> MemoryReport {
        let figures = self.chain.seal();
        MemoryReport {
            used: figures.used,
            capacity: figures.capacity,
            regions: figures.regions,
        }
    }
}

/// Bytes a memory retains and never links, with whether the figure is final:
/// what [`StartupMemory::retained_unlinked_bytes`] and
/// [`MemoryObserver::retained_unlinked_bytes`] report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RetainedUnlinked {
    /// The retained bytes, saturating at `isize::MAX`, where the figure is a
    /// lower bound.
    pub bytes: usize,
    /// No request that was in progress at sealing is still in progress, so
    /// `bytes` is final.
    pub settled: bool,
}

/// A read-only view of one [`StartupMemory`]'s figures, from
/// [`StartupMemory::observer`]. `Copy`, `Send` and `Sync`; it outlives
/// [`StartupMemory::seal`]. It can neither place nor seal, so it holds
/// nothing open.
#[derive(Clone, Copy)]
pub struct MemoryObserver {
    chain: &'static Chain,
}

impl fmt::Debug for MemoryObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        debug_figures(self.chain, "MemoryObserver", f)
    }
}

impl MemoryObserver {
    /// As [`StartupMemory::accounting`] on the observed memory, helping
    /// included.
    #[must_use]
    pub fn accounting(&self) -> MemoryAccounting {
        self.chain.figures_with_sealed().0
    }

    /// As [`StartupMemory::retained_unlinked_bytes`] on the observed memory.
    #[must_use]
    pub fn retained_unlinked_bytes(&self) -> RetainedUnlinked {
        self.chain.retained_unlinked()
    }
}

/// Fixed-capacity vector over startup memory. Never grows, never frees.
pub struct FixedVec<T: 'static> {
    // Safety invariant: the sole live capability to a permanent typed
    // reservation (not necessarily its own allocation); only0..len contains
    // initialized owned T. Tail is not read/dropped as T. No external ownership
    // aliases the prefix; converting/moving the vector consumes this capability.
    slots: &'static mut [MaybeUninit<T>],
    // Safety invariant: len<=slots.len(); prefix0..len is initialized valid T.
    len: usize,
}

impl<T: 'static> fmt::Debug for FixedVec<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FixedVec")
            .field("len", &self.len)
            .field("capacity", &self.slots.len())
            .finish()
    }
}

impl<T: 'static> FixedVec<T> {
    /// Appends a value.
    ///
    /// # Errors
    /// Returns [`StartupError::TableFull`] at capacity, never panics and never grows.
    /// # Safety-usable invariant
    /// Success moves value into the old len slot before increasing len by1;
    /// failure leaves the existing initialized prefix/length unchanged. All
    /// prior initialized elements keep their ownership, and no T is duplicated.
    pub fn push(&mut self, value: T) -> Result<(), StartupError> {
        let slot = self
            .slots
            .get_mut(self.len)
            .ok_or(StartupError::TableFull)?;
        slot.write(value);
        self.len = self.len.wrapping_add(1);
        Ok(())
    }

    /// Moves every initialized element of `source`, in order, into this vector's
    /// uninitialized tail, without materializing any element as a stack temporary.
    ///
    /// # Safety-usable invariant
    /// `Ok` appends exactly `source.len()` elements, bitwise-moved from
    /// `source`'s initialized prefix; no Clone, Drop, callback or caller code runs.
    /// `source` and its only capability are consumed, its moved-from cells are
    /// never read or dropped again, and `self.len` becomes old len plus
    /// `source.len()`. `Err` returns `source` unchanged and leaves `self` unchanged.
    pub(crate) fn append_moved(&mut self, source: FixedVec<T>) -> Result<(), FixedVec<T>> {
        let Some(end) = self.len.checked_add(source.len) else {
            return Err(source);
        };
        let Some(tail) = self.slots.get_mut(self.len..end) else {
            return Err(source);
        };
        let Some(initialized) = source.slots.get(..source.len) else {
            return Err(source);
        };
        // SAFETY:
        // Operation: `ptr::copy_nonoverlapping::<MaybeUninit<T>>(src, dst, n)`
        // with src = initialized.as_ptr(), dst = tail.as_mut_ptr(), n = tail.len().
        // Contract (std `ptr::copy_nonoverlapping`): src valid for reads and dst
        // valid for writes of n * size_of::<MaybeUninit<T>>() bytes, both properly
        // aligned, and the two byte ranges do not overlap.
        // Evidence:
        // - LOCAL FACT: `initialized` and `tail` come from checked slice `get`/
        //   `get_mut` calls, so both have exactly `source.len == end - self.len`
        //   elements (n). TYPE FACT (Reference: slice reference validity): a live
        //   `&[MaybeUninit<T>]` / `&mut [MaybeUninit<T>]` is non-null, aligned for
        //   MaybeUninit<T> (same alignment as T), dereferenceable for its whole
        //   extent within one allocation whose size fits isize, and readable /
        //   writable respectively, including the zero-length and zero-size cases.
        // - INVARIANT (FixedVec `slots`): each FixedVec's `slots` is the sole
        //   live capability to its reservation. `source` is a distinct FixedVec
        //   owned by value while `self` is exclusively borrowed, so both
        //   capabilities are live at once and no nonzero byte belongs to both:
        //   the two ranges are disjoint, even when both reservations lie in one
        //   region or allocation (no separate allocations are assumed). With a
        //   zero-size T or n == 0 the ranges are empty. MaybeUninit<T> copies
        //   need no initialization or validity of the bytes.
        // - LOCAL FACT: nothing between the checks and the copy mutates either
        //   vector or runs caller code.
        // Postcondition: tail[..n] holds bitwise moves of source's initialized
        // prefix, which by source's prefix invariant are n initialized valid T.
        // Those source cells are moved-from: `source` is consumed below and, as
        // FixedVec implements no Drop and nothing reads it again, no T is
        // duplicated or dropped twice. Source backing stays reserved (not freed).
        unsafe {
            core::ptr::copy_nonoverlapping(initialized.as_ptr(), tail.as_mut_ptr(), tail.len());
        }
        // Maintains `len`'s invariant: end <= slots.len() (checked get_mut), and the
        // old prefix plus the n cells just written form the initialized prefix.
        self.len = end;
        let _consumed = source;
        Ok(())
    }

    /// Number of elements.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the vector is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The initialized elements.
    #[must_use]
    /// # Safety-usable invariant
    /// Borrows exactly the initialized prefix, bounded by self's borrow. Does not
    /// initialize, move, duplicate ownership or expose the MaybeUninit tail.
    pub fn as_slice(&self) -> &[T] {
        // SAFETY: FixedVec's prefix invariant gives len initialized T and no
        // conflicting owner. MaybeUninit<T>'s element size/alignment plus
        // Reference array/slice layout prove identical stride and extent;
        // slots' typed allocation gives nonnull alignment/isize bounds, even
        // for ZST/len0. &self excludes mutation for the resulting borrow.
        unsafe { core::slice::from_raw_parts(self.slots.as_ptr().cast::<T>(), self.len) }
    }

    /// Consumes the vector into a `'static` slice for runtime handles.
    #[must_use]
    /// # Safety-usable invariant
    /// Consumes this vector's only mutable storage capability and exposes only
    /// its initialized prefix as a shared static slice. No destructor reclaims
    /// those elements; ownership cannot be recovered through this consumed vector.
    pub fn into_static_slice(self) -> &'static [T] {
        // SAFETY: FixedVec's prefix invariant gives initialized T and len bounds.
        // MaybeUninit element layout plus Reference array/slice layout preserves
        // extent/alignment/provenance. The backing is static and this consuming
        // method relinquishes the sole mutable capability; no Drop reclaims it.
        unsafe { core::slice::from_raw_parts(self.slots.as_ptr().cast::<T>(), self.len) }
    }
}

impl<T: 'static> IntoIterator for FixedVec<T> {
    type Item = T;
    type IntoIter = FixedVecIter<T>;
    fn into_iter(self) -> FixedVecIter<T> {
        FixedVecIter {
            slots: self.slots,
            next: 0,
            len: self.len,
        }
    }
}

/// Consuming iterator, so a list of setups can each enter runtime mode by value.
pub struct FixedVecIter<T: 'static> {
    // Safety invariant: only next..len remains initialized owned T; earlier
    // elements were moved out and cannot be read/dropped again by this iterator.
    slots: &'static mut [MaybeUninit<T>],
    // Safety invariant: next<=len<=slots.len(); advancing next consumes one item.
    next: usize,
    // Safety invariant: original initialized prefix bound, never increased.
    len: usize,
}

impl<T: 'static> fmt::Debug for FixedVecIter<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FixedVecIter")
            .field("remaining", &self.len.saturating_sub(self.next))
            .finish()
    }
}

impl<T: 'static> Iterator for FixedVecIter<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        if self.next >= self.len {
            return None;
        }
        let slot = self.slots.get(self.next)?;
        self.next = self.next.wrapping_add(1);
        // SAFETY: FixedVecIter's remaining-prefix invariant and the preceding
        // next<len/get check prove one initialized T. next advances before the
        // move-out without callbacks or wrap (old next<len<=usize::MAX), so the
        // old cell is no longer owned/read/dropped by this iterator. Typed storage
        // remains live/aligned, including ZST; forget can only leak unread items.
        Some(unsafe { slot.assume_init_read() })
    }
}

/// Test only: a memory's two initialization words, as fields.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct RecordingWords {
    /// `Chain.setups`'s count field.
    pub(crate) count: usize,
    /// `S_CLOSED` in `Chain.setups`.
    pub(crate) closed: bool,
    /// `S_RUNTIME` in `Chain.setups`.
    pub(crate) runtime: bool,
    /// `SEALED` in `Chain.state`.
    pub(crate) sealed: bool,
    /// `RUNTIME` in `Chain.state`.
    pub(crate) state_runtime: bool,
}

#[cfg(test)]
impl StartupMemory {
    /// Test only, compiled for this crate's own unit tests and enabled by no
    /// feature: with `Some(words)`, first stores both of this memory's
    /// initialization words exactly as `words` gives them (`count` at most
    /// `usize::MAX >> 2`); then returns both words as read. A preset is for a
    /// memory of the test's own on which no claim is alive and no request is
    /// in progress; a preset stores `Chain.state`'s request count as 0. Not
    /// for concurrent use.
    pub(crate) fn recording_words(&self, preset: Option<RecordingWords>) -> RecordingWords {
        if let Some(words) = preset {
            assert!(words.count <= S_COUNT_MAX, "{words:?}");
            let setups = (words.count << 2)
                | if words.closed { S_CLOSED } else { 0 }
                | if words.runtime { S_RUNTIME } else { 0 };
            let state = if words.sealed { SEALED } else { 0 }
                | if words.state_runtime { RUNTIME } else { 0 };
            self.chain.setups.store(setups, Ordering::SeqCst);
            self.chain.state.store(state, Ordering::SeqCst);
        }
        let setups = self.chain.setups.load(Ordering::SeqCst);
        let state = self.chain.state.load(Ordering::SeqCst);
        RecordingWords {
            count: setups >> 2,
            closed: setups & S_CLOSED != 0,
            runtime: setups & S_RUNTIME != 0,
            sealed: state & SEALED != 0,
            state_runtime: state & RUNTIME != 0,
        }
    }
}

#[cfg(test)]
mod setup_recording_tests {
    //! Setup recording on `Chain.setups`, on one thread: the step function,
    //! the last-claim decision, and `share_for_setup` on preset words. These
    //! fix each interleaving by presetting a word; none runs a concurrent seal
    //! or runtime entry, except the stress test at the end, which samples
    //! interleavings and guarantees none.
    #![allow(clippy::unwrap_used)]
    extern crate std;
    use super::*;
    use std::boxed::Box;
    use std::time::{Duration, Instant};
    use std::vec::Vec;

    /// A fresh memory of its own for each test, leaked like a static one.
    fn fresh_memory() -> StartupMemory {
        Box::leak(Box::new(StartupRegion::<4096>::new()))
            .claim()
            .unwrap()
    }

    fn word(count: usize, closed: bool, runtime: bool) -> usize {
        (count << 2) | if closed { S_CLOSED } else { 0 } | if runtime { S_RUNTIME } else { 0 }
    }

    /// `record_step` for each flag combination, both handle kinds and the
    /// counts 0, 1, `S_COUNT_MAX - 1` and `S_COUNT_MAX`: `S_CLOSED` refuses
    /// both kinds and comes before the width; `S_RUNTIME` refuses only the
    /// caller's handle; the full count gives `TableFull`; otherwise the step
    /// adds one unit and keeps both flags. `is_last` is true exactly for a
    /// count of 1, whatever the flags.
    #[test]
    fn record_step_refuses_by_flag_then_width_and_is_last_reads_only_the_count() {
        for closed in [false, true] {
            for runtime in [false, true] {
                for count in [0, 1, S_COUNT_MAX - 1, S_COUNT_MAX] {
                    let s = word(count, closed, runtime);
                    for caller in [false, true] {
                        let expected = if closed || (caller && runtime) {
                            Err(StartupError::RegionSealed)
                        } else if count == S_COUNT_MAX {
                            Err(StartupError::TableFull)
                        } else {
                            Ok(word(count + 1, closed, runtime))
                        };
                        assert_eq!(
                            record_step(s, caller),
                            expected,
                            "closed={closed} runtime={runtime} count={count} caller={caller}"
                        );
                    }
                    assert_eq!(
                        is_last(s),
                        count == 1,
                        "is_last: closed={closed} runtime={runtime} count={count}"
                    );
                }
            }
        }
    }

    /// Two setups; one enters runtime and ends, which seals nothing because
    /// the other is still recorded. When the other ends it is the last claim
    /// with `S_RUNTIME` set (and `S_CLOSED` clear; the case with `S_CLOSED`
    /// set is `a_last_claim_after_an_explicit_seal_changes_no_figure`), and the
    /// memory is sealed: `S_CLOSED` and `SEALED` are set and the caller's
    /// handle is refused.
    #[test]
    fn the_last_claim_seals_after_a_runtime_entry_and_an_earlier_claim_does_not() {
        let memory = fresh_memory();
        let (a, a_claim) = memory.share_for_setup().unwrap();
        let (_b, b_claim) = memory.share_for_setup().unwrap();
        a.note_runtime_started();
        drop(a_claim);
        let after_a = memory.recording_words(None);
        assert_eq!(
            after_a,
            RecordingWords {
                count: 1,
                runtime: true,
                state_runtime: true,
                ..RecordingWords::default()
            },
            "an earlier claim's end seals nothing"
        );
        drop(b_claim);
        let after_b = memory.recording_words(None);
        assert!(
            after_b.sealed && after_b.closed && after_b.count == 0,
            "the last claim sealed the memory: {after_b:?}"
        );
        assert_eq!(memory.bytes(1).err(), Some(StartupError::RegionSealed));
    }

    /// An explicit seal, then the last claim of a setup that entered runtime
    /// ends and seals again. Nothing panics, the words stay sealed with a
    /// count of 0, and the figures equal the explicit seal's report. That the
    /// second seal ran is not observed here; it changes nothing observable.
    #[test]
    fn a_last_claim_after_an_explicit_seal_changes_no_figure() {
        let memory = fresh_memory();
        let (setup, claim) = memory.share_for_setup().unwrap();
        let _ = setup.bytes(24).unwrap();
        setup.note_runtime_started();
        let report = memory.seal();
        drop(claim);
        let words = setup.recording_words(None);
        assert!(
            words.sealed && words.closed && words.count == 0,
            "{words:?}"
        );
        let accounting = setup.accounting();
        assert_eq!(
            (accounting.used, accounting.capacity, accounting.regions),
            (report.used, report.capacity, report.regions)
        );
    }

    /// With no runtime entry, the last claim's end leaves the memory open.
    #[test]
    fn the_last_claim_without_a_runtime_entry_leaves_the_memory_open() {
        let memory = fresh_memory();
        let (_setup, claim) = memory.share_for_setup().unwrap();
        drop(claim);
        assert_eq!(memory.recording_words(None), RecordingWords::default());
        assert!(memory.bytes(1).is_ok(), "still open");
    }

    /// `S_CLOSED` preset with `SEALED` clear, the state between a seal call's
    /// two writes. Through each handle kind the recording reads `S_CLOSED` and
    /// refuses with `RegionSealed`, records nothing and writes `SEALED`. Then
    /// both the caller's handle and a setup handle shared before the preset
    /// refuse a placement.
    #[test]
    fn a_setup_refused_through_s_closed_writes_sealed_and_records_nothing() {
        for through_setup_handle in [false, true] {
            let memory = fresh_memory();
            let (setup, claim) = memory.share_for_setup().unwrap();
            drop(claim);
            assert!(memory.bytes(1).is_ok() && setup.bytes(1).is_ok());
            let preset = RecordingWords {
                closed: true,
                ..RecordingWords::default()
            };
            let _ = memory.recording_words(Some(preset));
            let refused = if through_setup_handle {
                setup.share_for_setup()
            } else {
                memory.share_for_setup()
            };
            assert_eq!(
                refused.err(),
                Some(StartupError::RegionSealed),
                "through_setup_handle={through_setup_handle}"
            );
            assert_eq!(
                memory.recording_words(None),
                RecordingWords {
                    sealed: true,
                    ..preset
                },
                "the refusal wrote SEALED and recorded nothing"
            );
            assert_eq!(memory.bytes(1).err(), Some(StartupError::RegionSealed));
            assert_eq!(setup.bytes(1).err(), Some(StartupError::RegionSealed));
        }
    }

    /// `S_RUNTIME` preset with `RUNTIME` clear, the state between a runtime
    /// entry's two writes. The caller's handle refuses with `RegionSealed`,
    /// records nothing and writes `RUNTIME`, so its own placement is refused,
    /// while the memory stays unsealed. A setup handle shared before the
    /// preset still records and places. Its claim is then the last one ended
    /// with `S_RUNTIME` set, so it seals the memory.
    #[test]
    fn a_caller_setup_refused_through_s_runtime_writes_runtime_and_a_setup_handle_records() {
        let memory = fresh_memory();
        let (setup, claim) = memory.share_for_setup().unwrap();
        drop(claim);
        let preset = RecordingWords {
            runtime: true,
            ..RecordingWords::default()
        };
        let _ = memory.recording_words(Some(preset));
        assert_eq!(
            memory.share_for_setup().err(),
            Some(StartupError::RegionSealed)
        );
        assert_eq!(
            memory.recording_words(None),
            RecordingWords {
                state_runtime: true,
                ..preset
            },
            "the refusal wrote RUNTIME and recorded nothing"
        );
        assert_eq!(memory.bytes(1).err(), Some(StartupError::RegionSealed));
        let (_second, second_claim) = setup.share_for_setup().unwrap();
        assert_eq!(memory.recording_words(None).count, 1);
        assert!(setup.bytes(1).is_ok(), "a setup handle still places");
        drop(second_claim);
        let words = memory.recording_words(None);
        assert!(
            words.sealed && words.closed && words.count == 0,
            "{words:?}"
        );
    }

    /// A count preset at `S_COUNT_MAX`: both handle kinds refuse with
    /// `TableFull`, and neither word changes.
    #[test]
    fn a_full_setup_count_refuses_with_table_full_and_changes_neither_word() {
        let memory = fresh_memory();
        let (setup, claim) = memory.share_for_setup().unwrap();
        drop(claim);
        let preset = RecordingWords {
            count: S_COUNT_MAX,
            ..RecordingWords::default()
        };
        let _ = memory.recording_words(Some(preset));
        assert_eq!(
            memory.share_for_setup().err(),
            Some(StartupError::TableFull)
        );
        assert_eq!(setup.share_for_setup().err(), Some(StartupError::TableFull));
        assert_eq!(memory.recording_words(None), preset);
    }

    const STRESS_ROUNDS: usize = if cfg!(miri) { 2 } else { 200 };
    const STRESS_RECORDERS: usize = 3;
    /// Bound on each wait for the recorders, so a stuck thread fails the test.
    const STRESS_WAIT_LIMIT: Duration = Duration::from_secs(60);
    /// Bound on the recordings of one recorder in one round.
    const STRESS_RECORDING_LIMIT: usize = 1 << 20;

    /// Stress, evidence and not proof: in each round, recorder threads call
    /// `share_for_setup` on the caller's handle in a loop and hold every claim,
    /// while a sealer, once each recorder has recorded once, seals and then
    /// reads the recorded count. The successful recordings, plus the sealer's
    /// own setup, must equal that count, and every recorder must end refused
    /// with `RegionSealed`. A recording that is not ordered before the seal's
    /// `S_CLOSED` write would make the sum exceed the count read when it lands
    /// after that read. The
    /// interleavings are those the scheduler happens to produce; this can miss
    /// a defect that needs a rarer one.
    #[test]
    fn every_successful_recording_is_counted_by_the_seal_that_refuses_the_rest() {
        for round in 0..STRESS_ROUNDS {
            let memory = fresh_memory();
            let (sealer, sealer_claim) = memory.share_for_setup().unwrap();
            let started = std::sync::atomic::AtomicUsize::new(0);
            let mut held = Vec::new();
            let (recorded, counted) = std::thread::scope(|scope| {
                let recorders: Vec<_> = (0..STRESS_RECORDERS)
                    .map(|_| {
                        let memory = &memory;
                        let started = &started;
                        scope.spawn(move || {
                            let mut claims = Vec::new();
                            let refusal = loop {
                                match memory.share_for_setup() {
                                    Ok((_, claim)) => {
                                        if claims.is_empty() {
                                            started.fetch_add(1, Ordering::SeqCst);
                                        }
                                        claims.push(claim);
                                        assert!(
                                            claims.len() < STRESS_RECORDING_LIMIT,
                                            "round {round}: no refusal after {} recordings",
                                            claims.len()
                                        );
                                    }
                                    Err(error) => break error,
                                }
                            };
                            (refusal, claims)
                        })
                    })
                    .collect();
                let deadline = Instant::now() + STRESS_WAIT_LIMIT;
                while started.load(Ordering::SeqCst) < STRESS_RECORDERS {
                    assert!(
                        Instant::now() < deadline,
                        "round {round}: {} of {STRESS_RECORDERS} recorders started within {STRESS_WAIT_LIMIT:?}",
                        started.load(Ordering::SeqCst)
                    );
                    std::thread::yield_now();
                }
                let _ = sealer.seal();
                let counted = memory.recording_words(None).count;
                let mut recorded = 1; // the sealer's own setup
                for recorder in recorders {
                    let (refusal, claims) = recorder.join().unwrap();
                    assert_eq!(refusal, StartupError::RegionSealed, "round {round}");
                    recorded += claims.len();
                    held.push(claims);
                }
                (recorded, counted)
            });
            assert_eq!(
                recorded, counted,
                "round {round}: successful recordings against the count read after the seal"
            );
            assert_eq!(
                memory.recording_words(None).count,
                counted,
                "round {round}: no recording after the seal"
            );
            // No runtime entry, so ending the claims seals nothing more.
            drop(held);
            drop(sealer_claim);
        }
    }
}

#[cfg(test)]
mod append_moved_tests {
    #![allow(clippy::unwrap_used)]
    use super::StartupRegion;

    #[test]
    fn append_moved_moves_in_order_or_refuses_without_change() {
        static REGION: StartupRegion<4096> = StartupRegion::new();
        let memory = REGION.claim().unwrap();
        let mut source = memory.fixed_vec::<[u64; 3]>(3).unwrap();
        for k in 0..3_u64 {
            source.push([k, k + 1, k + 2]).unwrap();
        }
        let mut small = memory.fixed_vec::<[u64; 3]>(2).unwrap();
        // Refusal returns the unchanged source and leaves the destination empty.
        let source = small.append_moved(source).unwrap_err();
        assert_eq!((small.len(), source.len()), (0, 3));
        let mut dest = memory.fixed_vec::<[u64; 3]>(5).unwrap();
        dest.push([9, 9, 9]).unwrap();
        dest.append_moved(source).unwrap();
        assert_eq!(
            dest.as_slice(),
            &[[9, 9, 9], [0, 1, 2], [1, 2, 3], [2, 3, 4]]
        );
        // Zero-length and zero-size edge domains.
        let empty = memory.fixed_vec::<[u64; 3]>(0).unwrap();
        dest.append_moved(empty).unwrap();
        assert_eq!(dest.len(), 4);
        let mut units = memory.fixed_vec::<()>(4).unwrap();
        let mut more = memory.fixed_vec::<()>(3).unwrap();
        for _ in 0..3 {
            more.push(()).unwrap();
        }
        units.append_moved(more).unwrap();
        assert_eq!(units.len(), 3);
    }
}

#[cfg(test)]
mod placement_disposition_tests {
    //! OP-35 / P04 controls: a refused placement returns its value untouched,
    //! and growth links every region it obtains while the memory is not being
    //! sealed, so accounting counts it. A region returned to a request still in
    //! progress at sealing is retained instead; `seal_tests` covers that case.
    #![allow(clippy::unwrap_used)]
    extern crate std;
    use super::*;
    use core::sync::atomic::{AtomicUsize as Count, Ordering::SeqCst};

    #[derive(Debug)]
    struct Counted {
        drops: &'static Count,
        tag: u32,
        _bulk: [u8; 512],
    }
    impl Drop for Counted {
        fn drop(&mut self) {
            self.drops.fetch_add(1, SeqCst);
        }
    }

    #[test]
    fn a_refused_try_place_returns_the_value_untouched_and_runs_no_destructor() {
        static DROPS: Count = Count::new(0);
        static REGION: StartupRegion<256> = StartupRegion::new();
        let memory = REGION.claim().unwrap();
        let refused = memory
            .try_place(Counted {
                drops: &DROPS,
                tag: 7,
                _bulk: [0; 512],
            })
            .unwrap_err();
        assert!(
            matches!(refused.error(), StartupError::MemoryExhausted { .. }),
            "{refused:?}"
        );
        assert_eq!(DROPS.load(SeqCst), 0, "the refusal destroyed nothing");
        let value = refused.into_value();
        assert_eq!(value.tag, 7);
        assert_eq!(DROPS.load(SeqCst), 0);
        drop(value);
        assert_eq!(DROPS.load(SeqCst), 1, "only the owner's own drop ran");
    }

    #[test]
    fn a_sealed_handle_refuses_try_place_with_the_value_returned() {
        static DROPS: Count = Count::new(0);
        static REGION: StartupRegion<4096> = StartupRegion::new();
        let memory = REGION.claim().unwrap();
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let _ = memory.seal();
        let (error, value) = setup
            .try_place(Counted {
                drops: &DROPS,
                tag: 9,
                _bulk: [0; 512],
            })
            .unwrap_err()
            .into_parts();
        assert_eq!(error, StartupError::RegionSealed);
        assert_eq!((value.tag, DROPS.load(SeqCst)), (9, 0));
        core::mem::forget(value);
        assert_eq!(DROPS.load(SeqCst), 0);
    }

    #[test]
    fn an_accepted_try_place_is_never_dropped() {
        static DROPS: Count = Count::new(0);
        static REGION: StartupRegion<4096> = StartupRegion::new();
        // The placed value outlives the handle that placed it and is never dropped.
        let placed = {
            let memory = REGION.claim().unwrap();
            memory
                .try_place(Counted {
                    drops: &DROPS,
                    tag: 3,
                    _bulk: [1; 512],
                })
                .unwrap()
        };
        assert_eq!(placed.tag, 3);
        assert_eq!(DROPS.load(SeqCst), 0);
    }

    #[test]
    fn place_of_a_type_without_drop_glue_still_reports_the_refusal() {
        static REGION: StartupRegion<256> = StartupRegion::new();
        let memory = REGION.claim().unwrap();
        assert!(matches!(
            memory.place([0_u8; 512]),
            Err(StartupError::MemoryExhausted { requested: 512, .. })
        ));
    }

    #[test]
    fn accounting_names_bookkeeping_inside_used_capacity() {
        static REGION: StartupRegion<1024> = StartupRegion::new();
        let memory = REGION.claim().unwrap();
        let before = memory.accounting();
        assert_eq!((before.regions, before.capacity), (1, 1024));
        assert_eq!(before.used, before.overhead, "nothing placed yet");
        assert!(before.overhead >= size_of::<RegionHeader>() + size_of::<Chain>());
        let _ = memory.bytes(10).unwrap();
        let after = memory.accounting();
        assert_eq!(after.overhead, before.overhead);
        assert_eq!(after.used, before.used + 10);
    }

    // Three fixed regions handed out in order. The second request first grows
    // the same memory through a setup handle, so the outer growth loses the
    // race to link after the first region.
    static R0: StartupRegion<512> = StartupRegion::new();
    static R1: StartupRegion<1024> = StartupRegion::new();
    static R2: StartupRegion<2048> = StartupRegion::new();
    static RACE_CALLS: Count = Count::new(0);
    static RACER: std::sync::OnceLock<StartupMemory> = std::sync::OnceLock::new();
    struct RacingSource;
    impl RegionSource for RacingSource {
        fn region(&'static self, _min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
            match RACE_CALLS.fetch_add(1, SeqCst) {
                0 => R0.take(),
                1 => {
                    // A concurrent growth wins the link after the first region.
                    let _ = RACER.get().unwrap().bytes(700).unwrap();
                    R1.take()
                }
                2 => R2.take(),
                _ => None,
            }
        }
    }
    static RACING: RacingSource = RacingSource;

    #[test]
    fn a_region_that_loses_the_link_race_is_linked_and_counted() {
        let memory = StartupMemory::from_source(&RACING, 256).unwrap();
        let (setup, _claim) = memory.share_for_setup().unwrap();
        let _ = RACER.set(setup);
        let _ = memory.bytes(600).unwrap();
        let accounting = memory.accounting();
        assert_eq!(RACE_CALLS.load(SeqCst), 3);
        assert_eq!(accounting.regions, 3, "{accounting:?}");
        assert_eq!(
            accounting.capacity,
            512 + 2048 + 1024,
            "the race loser is usable capacity"
        );
        // Linked capacity is used before the source is asked again.
        let _ = memory.bytes(900).unwrap();
        assert_eq!(RACE_CALLS.load(SeqCst), 3);
    }

    static S0: StartupRegion<512> = StartupRegion::new();
    static S1: StartupRegion<128> = StartupRegion::new();
    static SHORT_CALLS: Count = Count::new(0);
    struct ShortSource;
    impl RegionSource for ShortSource {
        fn region(&'static self, _min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
            match SHORT_CALLS.fetch_add(1, SeqCst) {
                0 => S0.take(),
                1 => S1.take(),
                _ => None,
            }
        }
    }
    static SHORT: ShortSource = ShortSource;

    #[test]
    fn a_short_region_is_linked_and_its_request_refused_without_looping() {
        let memory = StartupMemory::from_source(&SHORT, 256).unwrap();
        assert!(matches!(
            memory.bytes(2000),
            Err(StartupError::MemoryExhausted { .. })
        ));
        assert_eq!(
            SHORT_CALLS.load(SeqCst),
            2,
            "one request asked the source once"
        );
        let accounting = memory.accounting();
        assert_eq!((accounting.regions, accounting.capacity), (2, 512 + 128));
    }
}

/// Test-only pause points in the startup-memory mechanism. Compiled only for
/// this crate's own unit tests; no feature enables them, `up_rust_test_hooks`
/// included, so no other build contains a point or its call.
///
/// Each point runs at most one closure, installed for the current thread and
/// taken out before it runs, so a closure that seals, places or starts a setup
/// cannot run itself again. A closure receives nothing from the mechanism: no
/// pointer and no value. Each point sits where the mechanism's invariants
/// hold, between two of its atomic steps, and stands for the concurrent event
/// its documentation names. A hook run on the same thread reproduces an
/// interleaving of those steps, not a stale read: ordering claims rest on the
/// model and on review, not on the tests that use these points.
#[cfg(test)]
pub(crate) mod hooks {
    extern crate std;
    use std::boxed::Box;
    use std::cell::RefCell;

    /// A pause point, named by the design's hook numbers.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(crate) enum Point {
        /// `reserve`, after the early state check passed: a seal completing
        /// between that check and the bump.
        H1,
        /// `reserve`, after the tail read open, before the admission: a seal
        /// between the walk and the admission.
        H2,
        /// `reserve`, after the admission, before the source call: an admitted
        /// request preempted before its call (a late start).
        H3,
        /// After a placement's deciding compare-exchange (the bump in
        /// `reserve`, or the link in `publish_after`, before the advance) and
        /// before it returns: a decided placement returning after a seal.
        H4,
        /// `Chain::seal`, after its `SEALED` write, before its sweep: a seal in
        /// progress.
        H5,
        /// `Chain::sweep_to_tail`, between a cursor's pre-load and its freeze:
        /// a freeze racing a bump.
        H6,
        /// `Chain::sweep_to_tail`, at an open tail, before the close: a link
        /// racing the close.
        H7,
        /// `RegionHeader::retain`, before the retained add: the add against
        /// its request's release and an observer.
        H8,
        /// `reserve`, after the source call returned, before what it returned
        /// is handled: a request whose call returned before a seal and whose
        /// handling is late.
        H9,
        /// `Chain::walk`, after a region's figures are added, before its
        /// `next` load: a seal completing while a report walks.
        H10,
        /// `StartupMemory::admit`, between its read of `state` and the
        /// admission compare-exchange: a seal between the admission's read
        /// and its write.
        Admit,
        /// `share_for_setup`, after the early state check passed, before the
        /// `setups` load: a seal or runtime entry between the check and the
        /// recording.
        HS1,
        /// `share_for_setup`, between a read of `setups` and the recording
        /// compare-exchange: another write to `setups` racing the recording.
        HS2,
        /// `Chain::seal`, between its `S_CLOSED` and `SEALED` writes: a seal
        /// call preempted after it closed recording.
        HS3,
        /// `note_runtime_started`, between its `S_RUNTIME` and `RUNTIME`
        /// writes: a runtime entry preempted after its first write.
        HS4,
    }

    const POINTS: usize = 15;

    /// One installed closure, or none.
    type Slot = Option<Box<dyn FnMut()>>;

    std::thread_local! {
        static HOOKS: RefCell<[Slot; POINTS]> =
            const { RefCell::new([const { None }; POINTS]) };
        /// Whether this thread has ever installed a hook. It needs no
        /// destructor, so reading it never registers one. `run` reads it
        /// first and touches `HOOKS`, whose first use registers a destructor
        /// (an allocation on some targets and toolchains), only on a thread
        /// that installed a hook; so placements in other tests' heap windows
        /// stay free of allocation.
        static ARMED: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    }

    /// Installs `hook` at `point` for this thread, replacing one not yet run.
    pub(crate) fn set(point: Point, hook: impl FnMut() + 'static) {
        ARMED.with(|armed| armed.set(true));
        HOOKS.with(|hooks| {
            if let Some(slot) = hooks.borrow_mut().get_mut(point as usize) {
                *slot = Some(Box::new(hook));
            }
        });
    }

    /// Removes every hook of this thread that has not run.
    pub(crate) fn clear() {
        HOOKS.with(|hooks| {
            for hook in hooks.borrow_mut().iter_mut() {
                *hook = None;
            }
        });
    }

    /// Whether a hook is still installed at `point` for this thread.
    pub(crate) fn pending(point: Point) -> bool {
        HOOKS.with(|hooks| matches!(hooks.borrow().get(point as usize), Some(Some(_))))
    }

    /// Runs `report` on this thread with a no-op hook at each of `H6`, `H7`
    /// and `H10`, removes those three hooks, and returns the report's result
    /// with whether none of them ran. A hook this thread had at one of those
    /// points is replaced. `H6` runs only where a sweep is about to freeze a
    /// cursor, `H7` only where a sweep is about to close an open tail, and
    /// `H10` only where a plain walk has passed a cursor that is not frozen.
    /// So when a figures report gives `true`, every cursor it read was
    /// already frozen and the tail was already closed: it read the final
    /// encodings with loads and completed no part of a seal's sweep.
    pub(crate) fn loads_only<R>(report: impl FnOnce() -> R) -> (R, bool) {
        const WATCHED: [Point; 3] = [Point::H6, Point::H7, Point::H10];
        for point in WATCHED {
            set(point, || {});
        }
        let result = report();
        let none_ran = WATCHED.iter().all(|&point| pending(point));
        HOOKS.with(|hooks| {
            let mut hooks = hooks.borrow_mut();
            for point in WATCHED {
                if let Some(slot) = hooks.get_mut(point as usize) {
                    *slot = None;
                }
            }
        });
        (result, none_ran)
    }

    /// Takes the hook at `point` out of this thread's table, then runs it.
    pub(super) fn run(point: Point) {
        if !ARMED.with(core::cell::Cell::get) {
            return;
        }
        let hook = HOOKS.with(|hooks| {
            hooks
                .borrow_mut()
                .get_mut(point as usize)
                .and_then(Option::take)
        });
        if let Some(mut hook) = hook {
            hook();
        }
    }
}

#[cfg(test)]
#[path = "memory_seal_tests.rs"]
mod seal_tests;

/// Test-only placement trace for the ARENA-001 exact planner. When a test
/// starts it on its own thread, every successful typed placement, slice or
/// aligned byte reservation records its element type, size, alignment, count
/// and absolute start address. Product and target builds contain none of it.
#[cfg(test)]
pub(crate) mod placement_trace {
    extern crate std;
    use core::mem::{align_of, size_of, MaybeUninit};
    use std::cell::RefCell;
    use std::vec::Vec;

    #[derive(Clone, Copy, Debug)]
    pub(crate) struct Entry {
        pub(crate) kind: &'static str,
        pub(crate) type_name: &'static str,
        pub(crate) elem_size: usize,
        pub(crate) align: usize,
        pub(crate) count: usize,
        pub(crate) addr: usize,
    }

    std::thread_local! {
        static TRACE: RefCell<Option<Vec<Entry>>> = const { RefCell::new(None) };
    }

    pub(crate) fn start() {
        TRACE.with(|t| *t.borrow_mut() = Some(Vec::new()));
    }

    pub(crate) fn take() -> Vec<Entry> {
        TRACE.with(|t| t.borrow_mut().take().unwrap_or_default())
    }

    fn push(entry: Entry) {
        TRACE.with(|t| {
            if let Some(v) = t.borrow_mut().as_mut() {
                v.push(entry);
            }
        });
    }

    pub(super) fn record<T>(kind: &'static str, count: usize, at: *mut MaybeUninit<u8>) {
        push(Entry {
            kind,
            type_name: core::any::type_name::<T>(),
            elem_size: size_of::<T>(),
            align: align_of::<T>(),
            count,
            addr: at as usize,
        });
    }

    pub(super) fn record_bytes(count: usize, align: usize, at: *mut MaybeUninit<u8>) {
        push(Entry {
            kind: "bytes",
            type_name: "u8",
            elem_size: 1,
            align,
            count,
            addr: at as usize,
        });
    }

    /// Absolute address of a region's first byte (the bump allocator's base).
    pub(crate) fn region_base<const N: usize>(region: &super::StartupRegion<N>) -> usize {
        region.bytes.get() as usize
    }
}

#[cfg(test)]
mod accounting_coherence_tests {
    // RSR-06: the four figures come from one traversal, so their relations
    // hold for every result while other handles grow the chain concurrently.
    extern crate std;
    use super::*;
    use crate::test_support::FixtureResult as _;
    use std::sync::atomic::{AtomicBool as StdBool, AtomicUsize as StdUsize, Ordering::SeqCst};

    const REGIONS: usize = 24;
    static POOL: [StartupRegion<512>; REGIONS] = [const { StartupRegion::new() }; REGIONS];
    static NEXT: StdUsize = StdUsize::new(0);
    struct Pool;
    impl RegionSource for Pool {
        fn region(&'static self, _min_len: usize) -> Option<&'static mut [MaybeUninit<u8>]> {
            let index = NEXT.fetch_add(1, SeqCst);
            POOL.get(index).and_then(StartupRegion::take)
        }
    }
    static POOL_SOURCE: Pool = Pool;

    #[test]
    fn accounting_relations_hold_under_concurrent_growth() {
        let memory = StartupMemory::from_source(&POOL_SOURCE, 256).require_fixture();
        let done = StdBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let (handle, claim) = memory.share_for_setup().require_fixture();
                scope.spawn(move || {
                    let _claim = claim;
                    // Each request forces growth once the current region is full.
                    while handle.bytes(200).is_ok() {}
                });
            }
            scope.spawn(|| {
                let mut last = MemoryAccounting::default();
                while !done.load(SeqCst) {
                    let now = memory.accounting();
                    assert!(
                        now.overhead <= now.used && now.used <= now.capacity,
                        "{now:?}"
                    );
                    assert!(
                        now.regions >= last.regions && now.capacity >= last.capacity,
                        "{now:?} {last:?}"
                    );
                    last = now;
                    std::thread::yield_now();
                }
            });
            while NEXT.load(SeqCst) <= REGIONS {
                std::thread::yield_now();
            }
            done.store(true, SeqCst);
        });
        let end = memory.accounting();
        assert_eq!(
            end.regions, REGIONS,
            "every obtained region is linked and counted"
        );
        assert!(
            end.overhead <= end.used && end.used <= end.capacity,
            "{end:?}"
        );
        let report = memory.seal();
        assert_eq!(
            (report.used, report.capacity, report.regions),
            (end.used, end.capacity, end.regions)
        );
    }
}
