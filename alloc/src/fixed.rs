//! Fixed-region allocator shared by external platform providers.
//!
//! This is a local allocator: it imposes no Send/Sync requirement on consumers.
//! Backing is static/caller-selected StartupRegion memory; there is no global
//! allocator fallback, private core access, OS allocation or second arena.

use core::alloc::{AllocError, Allocator, Layout};
use core::cell::Cell;
use core::fmt;
use core::ptr::NonNull;
use crate::memory::{MemoryAccounting, MemoryReport, StartupError, StartupMemory, StartupRegion};

/// This allocator's declared resource and failure policy, as its source
/// states it (`req~ssr-heap-declared~3`), for wires and bindings that
/// allocate through it to name with `ResourcePolicy::through`:
///
/// - requests: any `Layout`, zero-size included; refused when the claimed
///   region is exhausted, after `seal`, or while the handle is in use
///   (a reentrant call);
/// - acquisition never waits: a `Cell` handle and a fixed-source core
///   reservation run no caller code and take no lock;
/// - release never waits and cannot panic: `deallocate` only adds to a
///   saturating counter, and released bytes are retained, never reissued;
/// - growth and shrink use the standard default implementations, which take
///   a fresh reservation and copy, so either can be refused at exhaustion;
/// - one caller at a time (`!Sync`).
///
/// A `static`, so every wire or binding that links it names one provider.
///
/// Its own domain only: a provider built on this allocator for another
/// target or configuration names its own domain, and this statement is not
/// evidence for that configuration. Exhaustion here is a refusal to the
/// allocating operation; whether that operation propagates or aborts is
/// the caller's (an infallible collection method aborts).
pub static FIXED_STARTUP_ALLOCATOR_POLICY: up_rust_core::transport::ResourcePolicy = {
    use up_rust_core::transport::{
        Contexts, Exhaustion, Failure, ReleaseWaiting, RequestLimits, Resizing, ResourcePolicy,
        Retention, Waiting,
    };
    ResourcePolicy::undeclared("up-rust-alloc FixedStartupAllocator over one claimed region", "not applicable")
        .with_requests(RequestLimits::layout_only())
        .with_exhaustion(Exhaustion::Refused)
        .with_acquisition(Waiting::Never)
        .with_release(ReleaseWaiting::Never)
        .with_failure(Failure::Never)
        .with_contexts(Contexts::OneAtATime)
        .with_retention(Retention::RetainedForever)
        .with_resizing(Resizing::FreshReservation)
        .with_record("alloc/src/fixed.rs: FixedStartupAllocator")
};

/// A claimed fixed startup region exposed through Rust's standard Allocator.
///
/// Shared references are equivalent allocators, as specified by Allocator.
/// The allocator is not Clone/Copy and does not implement unstable allocator
/// extension traits. Its Cell makes shared cross-thread use unavailable.
/// Dropping or forgetting this handle never returns the permanent region.
pub struct FixedStartupAllocator {
    // Safety invariant: Some is the unique owned StartupMemory handle from a
    // successful fixed StartupRegion::claim (never from a custom RegionSource).
    // None carries no placement authority. All handed-out regions are permanent,
    // so neither moving this field nor sealing it invalidates issued blocks.
    memory: Cell<Option<StartupMemory>>,
    // Accounting only; no safety argument relies on these figures. Bytes
    // handed out by successful allocations, and bytes whose blocks callers
    // have deallocated. Deallocation never makes bytes reusable here, so the
    // difference is what callers still own; the rest is retained history.
    issued: Cell<usize>,
    released: Cell<usize>,
    // Linked-memory figures, captured when the handle is sealed.
    sealed: Cell<Option<MemoryAccounting>>,
}

/// What a [`FixedStartupAllocator`] has handed out and what it retains, by
/// what each figure measures (`req~ssr-memory-computable~3`). Plain counters
/// read without allocation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct FixedAllocatorAccounting {
    /// Bytes of every block issued so far, growth copies included.
    pub issued_bytes: usize,
    /// Bytes of issued blocks that callers still own (issued minus deallocated).
    pub live_bytes: usize,
    /// Issued bytes no caller owns any more: blocks deallocated or left behind
    /// by growth. They stay retained and are never reissued.
    pub retained_history_bytes: usize,
    /// The startup memory's own linked capacity, consumption and bookkeeping,
    /// which include alignment padding between blocks. Before seal these are
    /// read live; after seal they are the figures captured when this handle
    /// sealed. `None` only if no figures were captured.
    pub memory: Option<MemoryAccounting>,
}

impl fmt::Debug for FixedStartupAllocator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FixedStartupAllocator").finish_non_exhaustive()
    }
}

impl FixedStartupAllocator {
    /// [`FIXED_STARTUP_ALLOCATOR_POLICY`]: this allocator's declared policy,
    /// for wires and bindings to link with `ResourcePolicy::through`.
    #[must_use]
    pub fn policy() -> &'static up_rust_core::transport::ResourcePolicy {
        &FIXED_STARTUP_ALLOCATOR_POLICY
    }

    /// Claims a fixed region during initialization. Each region can be claimed once.
    ///
    /// # Errors
    /// Returns the core's already-claimed or insufficient-header-storage refusal.
    pub fn claim<const N: usize>(region: &'static StartupRegion<N>) -> Result<Self, StartupError> {
        let memory = region.claim()?;
        // Establish the field invariant with the fixed-source constructor only.
        Ok(Self {
            memory: Cell::new(Some(memory)),
            issued: Cell::new(0),
            released: Cell::new(0),
            sealed: Cell::new(None),
        })
    }

    /// Live, retained-history and linked-memory figures, kept apart.
    #[must_use]
    pub fn accounting(&self) -> FixedAllocatorAccounting {
        let issued = self.issued.get();
        let live = issued.saturating_sub(self.released.get());
        let memory = match self.memory.take() {
            Some(memory) => {
                let figures = memory.accounting();
                self.memory.set(Some(memory));
                Some(figures)
            }
            None => self.sealed.get(),
        };
        FixedAllocatorAccounting {
            issued_bytes: issued,
            live_bytes: live,
            retained_history_bytes: issued.saturating_sub(live),
            memory,
        }
    }

    /// Permanently ends allocation from this handle and reports linked core bytes.
    ///
    /// Existing allocations and their initialized values remain valid. Future
    /// allocation/growth attempts fail; pre-reserved Vec capacity remains usable.
    /// Returns None on a repeated call. This is allocator sealing, not admission
    /// of an SDK transport runtime or a proof of arbitrary collection behavior.
    pub fn seal(&self) -> Option<MemoryReport> {
        // Removing the handle prevents any future reservation. Core performs its
        // actual consuming seal; permanent regions outlive every outstanding
        // allocator reference. No borrowed owner or live allocation is touched.
        let memory = self.memory.take()?;
        self.sealed.set(Some(memory.accounting()));
        Some(memory.seal())
    }

    /// # Safety-usable invariant
    /// Success issues exactly layout.size() exclusive, nonnull, properly aligned
    /// bytes in one permanent core reservation; no already-issued block is
    /// touched. Failure exposes no block. The fixed-source core path cannot
    /// call user code or unwind; this method restores its sole StartupMemory
    /// handle before returning. No global allocation or backing free occurs.
    fn reserve(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        let memory = self.memory.take().ok_or(AllocError)?;
        let result = memory.aligned_bytes(layout.size(), layout.align());
        // The core method's fixed-source no-unwind/no-callback contract means
        // no safe reentrant seal/reservation can run while this handle is out.
        // Restore the same fixed handle on both success and refusal.
        self.memory.set(Some(memory));
        let bytes = result.map_err(|_| AllocError)?;
        let length = bytes.len();
        self.issued.set(self.issued.get().saturating_add(length));
        // Raw conversion relinquishes this exclusive MaybeUninit slice. It
        // neither reads bytes nor claims initialized u8 values; the allocated
        // extent and provenance come entirely from core's checked reservation.
        let pointer = NonNull::from(bytes).cast::<u8>();
        Ok(NonNull::slice_from_raw_parts(pointer, length))
    }
}

// SAFETY: `reserve` documents exact allocation extent/alignment, permanent
// validity, nonoverlap, no access to live issued blocks and no-unwind behavior.
// All constructors enforce a fixed core source; no caller callback participates.
// The handle owns no backing and has no Drop glue that can unwind. Moving,
// reference reborrowing and sealing preserve storage; no clone/equivalence API
// other than standard references is added. Cell prevents concurrent shared
// access and raw fixed-source calls cannot reenter. `deallocate` only adds the
// layout's size to a saturating accounting counter: logical ownership ends by
// the trait contract, but no byte is accessed and none is ever reissued; the
// counters are behavioral figures that no safety argument relies on. Every returned length equals requested size, so fitting layouts
// have that exact size/alignment. The standard default allocate_zeroed/grow/
// grow_zeroed/shrink implementations use these operations: fresh reservations
// are disjoint, successful reallocation copies only the documented extent and
// invalidates the old owner, while failure leaves the old allocation untouched.
// The trait's unsafe caller size/fitting preconditions discharge their internal
// assertions. Zero-sized blocks remain nonnull/aligned; zero-byte copies need
// no initialized payload. No operation reaches a process-global allocator.
unsafe impl Allocator for FixedStartupAllocator {
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        self.reserve(layout)
    }

    /// # Safety
    /// The caller must provide a currently allocated block of this allocator or
    /// an equivalent reference allocator, and a fitting layout, as required by
    /// Allocator::deallocate. This logically invalidates caller ownership but
    /// permanently retains backing; no bytes are accessed or made reusable.
    unsafe fn deallocate(&self, _pointer: NonNull<u8>, layout: Layout) {
        // Accounting only: the bytes stay retained and are never reissued.
        self.released.set(self.released.get().saturating_add(layout.size()));
    }
}

#[cfg(test)]
mod tests {
    //! P04: live bytes, retained growth history and linked memory are reported apart.
    #![allow(clippy::unwrap_used)]
    extern crate std;
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn accounting_separates_live_bytes_from_retained_growth_history() {
        static REGION: StartupRegion<4096> = StartupRegion::new();
        let allocator = FixedStartupAllocator::claim(&REGION).unwrap();
        let mut values: Vec<u8, &FixedStartupAllocator> = Vec::new_in(&allocator);
        values.try_reserve_exact(16).unwrap();
        values.extend_from_slice(&[1; 16]);
        values.try_reserve_exact(64).unwrap(); // growth leaves the 16-byte block behind
        let grown = allocator.accounting();
        assert_eq!(grown.live_bytes, values.capacity());
        assert_eq!(grown.issued_bytes, 16 + values.capacity());
        assert_eq!(grown.retained_history_bytes, 16);
        drop(values);
        let after = allocator.accounting();
        assert_eq!(after.live_bytes, 0);
        assert_eq!(after.retained_history_bytes, after.issued_bytes);
        let memory = after.memory.unwrap();
        assert!(memory.used >= after.issued_bytes + memory.overhead);
        let _ = allocator.seal();
        assert_eq!(allocator.accounting().memory, Some(memory), "captured at seal");
    }
}
