// SPDX-License-Identifier: Apache-2.0
//! New local owner controls. No middleware or native qualification is inferred.
extern crate std;
use super::*;
use crate::test_support::FixtureResult;
use std::{
    boxed::Box,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
};

struct Owner {
    drops: Rc<Cell<usize>>,
    panic_drop: bool,
    bytes: [u8; 8],
}
impl LocalFrame for Owner {
    fn encoded_metadata(&self) -> &[u8] {
        &[]
    }
    fn payload(&self) -> Option<LoanedPayload<'_>> {
        Some(LoanedPayload::new(
            &self.bytes,
            super::super::PayloadLoanProvenance::OpaqueTransportLoan,
        ))
    }
    fn peer(&self) -> PeerRef {
        PeerRef::UNKNOWN
    }
}
impl Drop for Owner {
    #[expect(
        clippy::panic,
        reason = "Intentional adversarial safe Drop checks that unwinding cannot release or reuse a live owner slot"
    )]
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
        if self.panic_drop {
            std::panic!("intentional hostile safe Drop");
        }
    }
}
fn slot() -> &'static Slot {
    Box::leak(Box::new(Slot {
        claimed: Cell::new(true),
        initialized: Cell::new(false),
        owner: UnsafeCell::new(MaybeUninit::uninit()),
    }))
}
#[test]
fn local_erasure_moves_inline_owner_without_duplicate_drop() {
    let drops = Rc::new(Cell::new(0));
    let erased = LocalRetainedFrame::new(Owner {
        drops: drops.clone(),
        panic_drop: false,
        bytes: [17; 8],
    });
    let mut claim = Claim { slot: slot() };
    claim.install(erased);
    assert_eq!(
        claim
            .owner()
            .require_fixture()
            .body()
            .require_fixture()
            .bytes(),
        &[17; 8]
    );
    assert_eq!(drops.get(), 0);
    let where_owned = claim.slot;
    drop(claim);
    assert_eq!(drops.get(), 1);
    assert!(!where_owned.claimed.get());
    assert!(!where_owned.initialized.get());
}
#[test]
fn local_forget_keeps_owner_and_credit_claimed() {
    let drops = Rc::new(Cell::new(0));
    let mut claim = Claim { slot: slot() };
    claim.install(LocalRetainedFrame::new(Owner {
        drops: drops.clone(),
        panic_drop: false,
        bytes: [9; 8],
    }));
    let where_owned = claim.slot;
    mem::forget(claim);
    assert_eq!(drops.get(), 0);
    assert!(where_owned.claimed.get());
    assert!(where_owned.initialized.get());
}
#[test]
fn hostile_drop_unwind_cannot_reuse_or_drop_old_owner_twice() {
    let drops = Rc::new(Cell::new(0));
    let mut claim = Claim { slot: slot() };
    claim.install(LocalRetainedFrame::new(Owner {
        drops: drops.clone(),
        panic_drop: true,
        bytes: [4; 8],
    }));
    let where_owned = claim.slot;
    assert!(catch_unwind(AssertUnwindSafe(|| drop(claim))).is_err());
    assert_eq!(drops.get(), 1);
    assert!(where_owned.claimed.get());
    assert!(!where_owned.initialized.get());
}
struct Setup {
    cancelled: Rc<Cell<usize>>,
    activated: Rc<Cell<usize>>,
}
struct Running;
impl Drop for Setup {
    fn drop(&mut self) {
        self.cancelled.set(self.cancelled.get() + 1);
    }
}
impl LocalBindingSetup for Setup {
    type Running = Running;
    fn held_capacity(&self) -> usize {
        2
    }
    fn activate(self) -> Result<Running, LocalError> {
        self.activated.set(self.activated.get() + 1);
        Ok(Running)
    }
}
impl LocalReceive for Running {
    fn receive(&self, _: &ReceiveBudget) -> Result<Option<LocalRetainedFrame>, LocalError> {
        Ok(None)
    }
}
#[test]
fn setup_cancel_consumes_binding_once_without_activation() {
    let cancelled = Rc::new(Cell::new(0));
    let activated = Rc::new(Cell::new(0));
    let memory = Box::leak(Box::new(crate::memory::StartupRegion::<8192>::new()))
        .claim()
        .require_fixture();
    let setup = LocalTransportSetup::new_in(
        &memory,
        Setup {
            cancelled: cancelled.clone(),
            activated: activated.clone(),
        },
    )
    .require_fixture();
    drop(setup);
    assert_eq!(cancelled.get(), 1);
    assert_eq!(activated.get(), 0);
}
#[test]
#[expect(
    clippy::drop_non_drop,
    reason = "Dropping the handle is the step under test; by design it has no destructor"
)]
fn activation_retains_runtime_after_handle_drop() {
    let cancelled = Rc::new(Cell::new(0));
    let activated = Rc::new(Cell::new(0));
    let memory = Box::leak(Box::new(crate::memory::StartupRegion::<8192>::new()))
        .claim()
        .require_fixture();
    let setup = LocalTransportSetup::new_in(
        &memory,
        Setup {
            cancelled,
            activated: activated.clone(),
        },
    )
    .require_fixture();
    let runtime = setup.enter_runtime().require_fixture();
    let state = runtime.state;
    assert_eq!(activated.get(), 1);
    drop(runtime);
    assert!(state
        .binding
        .receive(&ReceiveBudget::new(1))
        .require_fixture()
        .is_none());
}

// TRACE-1 tags for the four activation-preflight controls below: partial evidence only.
// Host fixtures with heap-leaked startup regions and safe test bindings. Not shown: route
// or setter naming, the other mode-entry conditions, sealing when the last setup enters,
// static-only memory, restart or successor recovery, foreign activation, native resources.
// [utest->req~ssr-mode-entry~4] method: test; partial evidence: refused entry, no runtime value
// [utest->req~ssr-mode-init-failure~2] method: test; partial evidence: error, no activation, one cancel
// [utest->req~ssr-memory-sealed~3] method: test; partial evidence: no placement after an early seal
#[test]
fn preflight_sealed_runtime_state_never_activates_binding() {
    let cancelled = Rc::new(Cell::new(0));
    let activated = Rc::new(Cell::new(0));
    let memory = Box::leak(Box::new(crate::memory::StartupRegion::<8192>::new()))
        .claim()
        .require_fixture();
    let setup = LocalTransportSetup::new_in(
        &memory,
        Setup {
            cancelled: cancelled.clone(),
            activated: activated.clone(),
        },
    )
    .require_fixture();
    let _ = memory.seal();
    assert!(matches!(
        setup.enter_runtime(),
        Err(LocalError::Memory(
            crate::memory::StartupError::RegionSealed
        ))
    ));
    assert_eq!(activated.get(), 0);
    assert_eq!(cancelled.get(), 1);
}

struct LargeRunning([u8; 16384]);
impl LocalReceive for LargeRunning {
    fn receive(&self, _: &ReceiveBudget) -> Result<Option<LocalRetainedFrame>, LocalError> {
        let _ = &self.0;
        Ok(None)
    }
}
struct LargeSetup {
    cancelled: Rc<Cell<usize>>,
    activated: Rc<Cell<usize>>,
}
impl Drop for LargeSetup {
    fn drop(&mut self) {
        self.cancelled.set(self.cancelled.get() + 1);
    }
}
impl LocalBindingSetup for LargeSetup {
    type Running = LargeRunning;
    fn held_capacity(&self) -> usize {
        1
    }
    fn activate(self) -> Result<LargeRunning, LocalError> {
        self.activated.set(self.activated.get() + 1);
        Ok(LargeRunning([0; 16384]))
    }
}
// [utest->req~ssr-mode-entry~4] method: test; partial evidence: Running exhaustion refuses entry
// [utest->req~ssr-mode-init-failure~2] method: test; partial evidence: error before activation, one cancel
#[test]
fn preflight_running_exhaustion_cancels_before_foreign_commit() {
    let cancelled = Rc::new(Cell::new(0));
    let activated = Rc::new(Cell::new(0));
    let memory = Box::leak(Box::new(crate::memory::StartupRegion::<4096>::new()))
        .claim()
        .require_fixture();
    let setup = LocalTransportSetup::new_in(
        &memory,
        LargeSetup {
            cancelled: cancelled.clone(),
            activated: activated.clone(),
        },
    )
    .require_fixture();
    assert!(matches!(
        setup.enter_runtime(),
        Err(LocalError::Memory(
            crate::memory::StartupError::MemoryExhausted { .. }
        ))
    ));
    assert_eq!(activated.get(), 0);
    assert_eq!(cancelled.get(), 1);
}

struct RefusingSetup {
    cancelled: Rc<Cell<usize>>,
    attempted: Rc<Cell<usize>>,
}
impl Drop for RefusingSetup {
    fn drop(&mut self) {
        self.cancelled.set(self.cancelled.get() + 1);
    }
}
impl LocalBindingSetup for RefusingSetup {
    type Running = Running;
    fn held_capacity(&self) -> usize {
        1
    }
    fn activate(self) -> Result<Running, LocalError> {
        self.attempted.set(self.attempted.get() + 1);
        Err(LocalError::Binding)
    }
}
// [utest->req~ssr-mode-entry~4] method: test; partial evidence: binding refusal, no runtime value
// [utest->req~ssr-mode-init-failure~2] method: test; partial evidence: error, consumed setup dropped once
#[test]
fn preflight_binding_refusal_cancels_once_without_runtime_publication() {
    let cancelled = Rc::new(Cell::new(0));
    let attempted = Rc::new(Cell::new(0));
    let memory = Box::leak(Box::new(crate::memory::StartupRegion::<8192>::new()))
        .claim()
        .require_fixture();
    let setup = LocalTransportSetup::new_in(
        &memory,
        RefusingSetup {
            cancelled: cancelled.clone(),
            attempted: attempted.clone(),
        },
    )
    .require_fixture();
    assert!(matches!(setup.enter_runtime(), Err(LocalError::Binding)));
    assert_eq!(attempted.get(), 1);
    assert_eq!(cancelled.get(), 1);
}

struct SealingSetup {
    memory: StartupMemory,
}
impl LocalBindingSetup for SealingSetup {
    type Running = Running;
    fn held_capacity(&self) -> usize {
        1
    }
    fn activate(self) -> Result<Running, LocalError> {
        let _ = self.memory.seal();
        Ok(Running)
    }
}
// [utest->req~ssr-mode-entry~4] method: test; partial evidence: no placement after binding activation
// [utest->req~ssr-memory-sealed~3] method: test; partial evidence: placement after the seal is refused
#[test]
fn preflight_commit_does_not_reserve_after_binding_activation() {
    let memory = Box::leak(Box::new(crate::memory::StartupRegion::<8192>::new()))
        .claim()
        .require_fixture();
    let (memory_to_seal, _extra_setup_claim) = memory.share_for_setup().require_fixture();
    let setup = LocalTransportSetup::new_in(
        &memory,
        SealingSetup {
            memory: memory_to_seal,
        },
    )
    .require_fixture();
    // activate seals all new placements. Returning a runtime proves the SDK
    // commit uses only the previously reserved Running/RuntimeState storage.
    let runtime = setup.enter_runtime().require_fixture();
    assert!(runtime
        .state
        .binding
        .receive(&ReceiveBudget::new(1))
        .require_fixture()
        .is_none());
    assert!(matches!(
        memory.place(1u8),
        Err(crate::memory::StartupError::RegionSealed)
    ));
}

/// A local binding with a chosen held-owner capacity that counts its drops
/// and activations.
struct CapacityBinding {
    capacity: usize,
    drops: Rc<Cell<usize>>,
    activated: Rc<Cell<usize>>,
}
impl Drop for CapacityBinding {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}
impl LocalBindingSetup for CapacityBinding {
    type Running = Running;
    fn held_capacity(&self) -> usize {
        self.capacity
    }
    fn activate(self) -> Result<Running, LocalError> {
        self.activated.set(self.activated.get() + 1);
        Ok(Running)
    }
}

/// A memory of its own with `preset` stored in its two initialization
/// words, and no claim alive on it.
fn preset_local_memory(preset: crate::memory::RecordingWords) -> StartupMemory {
    let memory = Box::leak(Box::new(crate::memory::StartupRegion::<8192>::new()))
        .claim()
        .require_fixture();
    let _ = memory.recording_words(Some(preset));
    memory
}

/// Calls `try_new_in` with a fresh binding of `capacity`, requires a refusal,
/// and returns its error and the returned binding's drop and activation
/// counts, read before the returned binding is dropped.
fn local_refusal(memory: &StartupMemory, capacity: usize) -> (LocalError, usize, usize) {
    let drops = Rc::new(Cell::new(0));
    let activated = Rc::new(Cell::new(0));
    let refused = LocalTransportSetup::try_new_in(
        memory,
        CapacityBinding {
            capacity,
            drops: drops.clone(),
            activated: activated.clone(),
        },
    )
    .err()
    .require_fixture();
    let (error, binding) = refused.into_parts();
    let counts = (drops.get(), activated.get());
    drop(binding);
    (error, counts.0, counts.1)
}

/// A local setup whose recording would cross the completion of its memory's
/// sealing is refused at construction. The interleaving is fixed by a preset:
/// `S_CLOSED` set and `SEALED` clear, the state between a seal call's two
/// writes. `try_new_in` refuses with `LocalError::Memory(RegionSealed)`, the
/// binding comes back undropped and unactivated, and the memory is then
/// sealed with no setup recorded, so the refusal is ordered after the seal
/// began. This does not run a concurrent seal.
#[test]
fn a_local_setup_whose_recording_would_cross_a_seal_in_progress_is_refused_at_construction() {
    let preset = crate::memory::RecordingWords {
        closed: true,
        ..Default::default()
    };
    let memory = preset_local_memory(preset);
    assert_eq!(
        local_refusal(&memory, 2),
        (
            LocalError::Memory(crate::memory::StartupError::RegionSealed),
            0,
            0
        )
    );
    assert_eq!(
        memory.recording_words(None),
        crate::memory::RecordingWords {
            sealed: true,
            ..preset
        },
        "sealed by the refusal, nothing recorded"
    );
}

/// A memory whose setup count is preset at its width refuses a local setup
/// with `LocalError::Memory(TableFull)`, with the binding returned, and
/// neither initialization word changes.
#[test]
fn a_full_setup_count_refuses_a_local_setup_with_table_full() {
    let preset = crate::memory::RecordingWords {
        count: usize::MAX >> 2,
        ..Default::default()
    };
    let memory = preset_local_memory(preset);
    assert_eq!(
        local_refusal(&memory, 2),
        (
            LocalError::Memory(crate::memory::StartupError::TableFull),
            0,
            0
        )
    );
    assert_eq!(memory.recording_words(None), preset);
}

/// Error precedence at a local setup's start: a zero held-owner capacity is
/// refused first, on a memory sealed by `StartupMemory::seal` and on memories
/// preset with `S_CLOSED` or a full count, and the recording word is not
/// touched (a preset memory's words are unchanged, so no `SEALED` was
/// written by a refused recording).
#[test]
fn a_zero_capacity_local_setup_is_refused_before_its_memory_is_consulted() {
    let zero = (LocalError::Refused("zero held-owner capacity"), 0, 0);
    let sealed = Box::leak(Box::new(crate::memory::StartupRegion::<8192>::new()))
        .claim()
        .require_fixture();
    let (handle, claim) = sealed.share_for_setup().require_fixture();
    drop(claim);
    let _ = sealed.seal();
    assert_eq!(local_refusal(&handle, 0), zero, "sealed");
    for preset in [
        crate::memory::RecordingWords {
            closed: true,
            ..Default::default()
        },
        crate::memory::RecordingWords {
            count: usize::MAX >> 2,
            ..Default::default()
        },
    ] {
        let memory = preset_local_memory(preset);
        assert_eq!(local_refusal(&memory, 0), zero, "{preset:?}");
        assert_eq!(memory.recording_words(None), preset, "{preset:?}");
    }
}

/// TR-local and the two-thread form of the crossing refusal for
/// `try_new_in`. One thread: a seal (a group return's) completes between the
/// setup's early check and its recording (HS1). Two threads: the recording
/// parks after its early check (HS1) while a seal call parks between its
/// `S_CLOSED` and `SEALED` writes (HS3) and lets it resume. Either way
/// `try_new_in` is refused with `LocalError::Memory(RegionSealed)`, the
/// binding comes back undropped and unactivated, and the memory is sealed.
#[test]
fn a_local_setup_racing_a_seal_is_refused_with_its_binding_returned() {
    use crate::memory::hooks::{self, Point};
    use std::sync::mpsc;
    let wait = std::time::Duration::from_secs(10);
    let sealed = (
        LocalError::Memory(crate::memory::StartupError::RegionSealed),
        0,
        0,
    );
    let group_seal = |memory: &StartupMemory| {
        let (setup, claim) = memory.share_for_setup().require_fixture();
        let link = setup.reserve_group_link().require_fixture();
        move || {
            let mut group = crate::memory::GroupSeal::new();
            group.add(link);
            drop(group);
            drop(claim);
        }
    };

    let memory = preset_local_memory(crate::memory::RecordingWords::default());
    let mut seal = Some(group_seal(&memory));
    hooks::set(Point::HS1, move || seal.take().require_fixture()());
    assert_eq!(local_refusal(&memory, 2), sealed, "one thread");
    assert_eq!(
        memory.bytes(1).err(),
        Some(crate::memory::StartupError::RegionSealed)
    );

    let memory = preset_local_memory(crate::memory::RecordingWords::default());
    let seal = group_seal(&memory);
    let (arrived_tx, arrived_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (done_tx, done_rx) = mpsc::channel();
    let memory_ref = &memory;
    std::thread::scope(|scope| {
        let q = scope.spawn(move || {
            hooks::set(Point::HS1, move || {
                arrived_tx.send(()).require_fixture();
                release_rx.recv_timeout(wait).require_fixture();
            });
            let refusal = local_refusal(memory_ref, 2);
            done_tx.send(()).require_fixture();
            refusal
        });
        arrived_rx.recv_timeout(wait).require_fixture();
        hooks::set(Point::HS3, move || {
            release_tx.send(()).require_fixture();
            done_rx.recv_timeout(wait).require_fixture();
        });
        seal();
        assert_eq!(q.join().require_fixture(), sealed, "two threads");
    });
    assert_eq!(
        memory.bytes(1).err(),
        Some(crate::memory::StartupError::RegionSealed)
    );
}
