//! SDK-owned single-core AN500 / SiFive E platform. This is an experimental BSP
//! mechanism, not an RTOS or finite-J qualification. No runtime resource creation.
//! Device and asynchronous-entry obligations are supplied by the owned image,
//! not by arbitrary safe Platform callers. See the startup crate's image contract.

use super::atomic::AtomicU32;
use super::exclusion::Exclusion;
use super::{
    ClockError, Monotonic, MonotonicGuard, Platform, PlatformError, PlatformInit, PlatformOp,
    WaitResult,
};
use core::cell::UnsafeCell;
mod decision;
#[cfg(up_rust_native32_model = "cortex-m7-an500")]
#[path = "mcu/m7.rs"]
mod device;
#[cfg(up_rust_native32_model = "riscv32-sifive-e")]
#[path = "mcu/rv32.rs"]
mod device;
pub(crate) mod service;
mod wait;

/// Initialization inputs from the selected bootloader/provisioning environment.
/// Neither an elapsed timer nor a compile pass supplies entropy or Unix time.
/// Accuracy and seed quality are platform qualification inputs, not memory-safety
/// premises. Empty/absent resources fail at their existing SDK setup boundary.
pub struct BootResources {
    /// Unix milliseconds at SDK boot initialization, if supplied by the platform.
    pub unix_time_ms: Option<u64>,
    /// Distinct initialization seed bytes. Consumed once; never refilled at runtime.
    pub entropy: &'static [u8],
}

impl core::fmt::Debug for BootResources {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BootResources")
            .field("wall_time_supplied", &self.unix_time_ms.is_some())
            .field("entropy_bytes", &self.entropy.len())
            .finish_non_exhaustive()
    }
}

/// Stateless native spelling. Boot initialization belongs to the SDK entry.
#[derive(Clone, Copy, Debug, Default)]
pub struct Native;
static RUNTIME: &dyn Platform = &Native;

// The one guard over this backend's monotonic clock. `const`-initialized: no
// first-use state. Every Native value returns it, so every native read in the
// image shares one mark.
static GUARD: MonotonicGuard = MonotonicGuard::new();

/// Runs the opt-in white-box autonomous-worker mechanism control once.
/// This fixture privately arms one route; it does not admit production timing.
/// Errors are fixture stage codes, not platform qualification results.
#[cfg(up_rust_mcu_service_control)]
#[doc(hidden)]
pub fn autonomous_worker_control() -> Result<(), u32> {
    crate::transport::mode::mcu_service_control::run()
}

/// A private masked cell. No reference, guard, closure, or mutation API is public.
pub(super) struct Masked<T> {
    gate: Exclusion,
    // Safety invariant: initialized T, accessed only under this gate, with no
    // synchronous reentry into this cell while a reference to its data exists.
    data: UnsafeCell<T>,
}
impl<T> Masked<T> {
    const fn new(value: T) -> Self {
        Self {
            gate: Exclusion::new(),
            data: UnsafeCell::new(value),
        }
    }
    /// # Safety
    /// The caller supplies crate-controlled, callback-free code that cannot
    /// reenter this cell, expose an alias, unwind across a foreign boundary, or
    /// hand off execution while its temporary reference exists. The returned
    /// result cannot borrow T. All cells use the same SDK-owned interrupt mask.
    /// Under these premises f receives exclusive initialized T until it returns.
    unsafe fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let _guard = self.gate.enter();
        // SAFETY: field invariant supplies alignment, initialization and liveness.
        // Exclusion masks every admitted competing context; with's precondition
        // excludes synchronous reentry. The borrow ends before guard restoration,
        // and FnOnce's unbound input lifetime cannot escape as the returned R.
        f(unsafe { &mut *self.data.get() })
    }
}
// SAFETY: Masked's invariant and with's contract serialize all access and forbid
// escaping aliases. T: Send allows sequential access from admitted contexts.
unsafe impl<T: Send> Sync for Masked<T> {}

struct BootState {
    resources: Option<&'static BootResources>,
    entropy_used: usize,
    start_ns: u64,
    // The highest device reading accepted so far. `try_now` reports a reading
    // below it as `SteppedBack`, never returns it in place of a reading, and
    // raises it to each reading it returns. `now` still latches it, as before,
    // until the final migration.
    max_ns: u64,
    stack_bytes: usize,
}
static BOOT: Masked<BootState> = Masked::new(BootState {
    resources: None,
    entropy_used: 0,
    start_ns: 0,
    max_ns: 0,
    stack_bytes: 0,
});

/// SDK startup entry; ordinary applications use the owned BSP's safe entry macro.
///
/// # Safety
/// The defining image must satisfy the exact native32 owned-image contract:
/// initialized RAM/stack, single privileged execution core, owned vectors/trap,
/// terminal faults, and no competing MMIO owner. Call once before application
/// entry with all configurable interrupts masked. `stack_bytes` must describe
/// the live reserved startup/interrupt stack in that image. Resources are shared
/// permanently. Both outcomes preserve the caller's global interrupt mask.
/// Success initializes the devices once, configures and checks the owned source
/// enables (and equal M7 Timer0/PendSV priorities), and publishes complete boot
/// state before returning. Failure leaves ordinary startup unadmitted and must
/// terminate initialization without enabling interrupts or using the platform.
#[doc(hidden)]
pub unsafe fn initialize(resources: &'static BootResources, stack_bytes: usize) -> bool {
    // SAFETY: local closure touches only BOOT and fixed device registers, invokes
    // no callback and returns copied bool. Caller supplies exclusive startup and
    // device ownership. The mask remains held during all initial device writes.
    unsafe {
        BOOT.with(|state| {
            if state.resources.is_some() || stack_bytes == 0 {
                return false;
            }
            if !device::initialize() {
                return false;
            }
            let now = device::now_ns();
            state.start_ns = now;
            state.max_ns = now;
            state.stack_bytes = stack_bytes;
            state.resources = Some(resources);
            true
        })
    }
}

fn ready() -> bool {
    // SAFETY: callback-free copied field; no alias or nested BOOT access.
    unsafe { BOOT.with(|s| s.resources.is_some()) }
}
fn stack_bytes() -> usize {
    // SAFETY: callback-free copied field; no alias or nested BOOT access.
    unsafe { BOOT.with(|s| s.stack_bytes) }
}

impl Platform for Native {
    fn now(&self) -> Monotonic {
        // SAFETY: device read is fixed MMIO and invokes no Rust callback; no
        // mutable reference escapes. The state max latches saturation/rollback.
        Monotonic(unsafe {
            BOOT.with(|s| {
                if s.resources.is_none() {
                    return 0;
                }
                s.max_ns = s.max_ns.max(device::now_ns());
                s.max_ns
            })
        })
    }
    /// Reads the device clock. Before the boot entry: [`ClockError::NotReady`].
    /// A reading below the highest one accepted so far:
    /// [`ClockError::SteppedBack`]. A device reading whose nanoseconds do not
    /// fit `u64`: [`ClockError::OutOfRange`]. Never a substitute time. Every
    /// reading it returns is the value `now` returns for that device reading.
    fn try_now(&self) -> Result<Monotonic, ClockError> {
        // SAFETY: Masked::with's precondition holds. The closure is
        // crate-controlled and callback-free: it copies two scalar fields, calls
        // the pure decision::read with the fixed-MMIO device::try_now_ns (which
        // touches no Rust storage and no cell), and assigns one scalar field. It
        // does not reenter BOOT or any other cell, exposes no alias, cannot
        // unwind across a foreign boundary, hands off no execution, and returns
        // an owned Result that borrows nothing from the state.
        unsafe {
            BOOT.with(|s| {
                let reading = decision::read(s.resources.is_some(), s.max_ns, device::try_now_ns)?;
                s.max_ns = reading.0;
                Ok(reading)
            })
        }
    }
    /// Unix time from the boot entry's supplied time and the monotonic reading
    /// of [`Platform::try_now`]. `None` when that read fails, as when no boot
    /// time was supplied.
    fn unix_time_ms(&self) -> Option<u64> {
        let read = self.try_now();
        // SAFETY: the closure copies boot fields and calls the pure, checked
        // decision::unix_time_ms on them and the copied reading taken before
        // it. No reentry into BOOT (the read ended before), no callback, no
        // alias; it returns an owned Option.
        unsafe {
            BOOT.with(|s| {
                let base = s.resources.and_then(|r| r.unix_time_ms);
                decision::unix_time_ms(read, base, s.start_ns)
            })
        }
    }
    /// Thread-mode wait. It runs no hook (R4-01): its caller is an SDK wait
    /// that may itself be native work, so a hook delivered here would run
    /// inside it. Hook requests the owned interrupt cycle recorded stay
    /// recorded for `TransportRuntime::deliver_deferred_wakes`, and for the end
    /// of `TransportRuntime::wait`/`service`/`pump` where that call served no
    /// native route; the cycle's SDK-owned notification is what ends this wait.
    fn wait(&self, word: &AtomicU32, expected: u32, deadline: Option<Monotonic>) -> WaitResult {
        wait::wait(word, expected, deadline)
    }
    fn wake_one(&self, word: &AtomicU32) {
        wait::wake(word, false);
        service::wake(word);
    }
    fn wake_all(&self, word: &AtomicU32) {
        wait::wake(word, true);
        service::wake(word);
    }
    /// This backend's one static guard: every native read in the image shares its mark.
    fn monotonic_guard(&self) -> Option<&MonotonicGuard> {
        Some(&GUARD)
    }
}
impl PlatformInit for Native {
    fn runtime(&'static self) -> &'static dyn Platform {
        RUNTIME
    }
    fn entropy(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        let error = PlatformError {
            op: PlatformOp::Entropy,
            code: 0,
        };
        // SAFETY: bounded slice copying and checked cursor arithmetic only;
        // caller's exclusive slice cannot alias this private BOOT storage.
        // No reference to the private state or seed cursor escapes the interval.
        unsafe {
            BOOT.with(|s| {
                let bytes = s.resources.ok_or(error)?.entropy;
                let end = s.entropy_used.checked_add(out.len()).ok_or(error)?;
                let source = bytes.get(s.entropy_used..end).ok_or(error)?;
                out.copy_from_slice(source);
                s.entropy_used = end;
                Ok(())
            })
        }
    }
    /// Resident-RAM images require no OS prefault operation. The trait's caller
    /// extent/provenance contract is retained; this backend dereferences nothing.
    unsafe fn prefault(&self, _: *mut u8, _: usize) -> Result<(), PlatformError> {
        if ready() {
            Ok(())
        } else {
            Err(PlatformError {
                op: PlatformOp::Prefault,
                code: 0,
            })
        }
    }
    fn prepare_deadline_service(
        &'static self,
        memory: &crate::memory::StartupMemory,
        request: crate::transport::DeadlineServiceRequest,
    ) -> Result<crate::transport::PreparedDeadlineService, crate::transport::error::StartupError>
    {
        crate::transport::PreparedDeadlineService::prepare_native(memory, self, request)
    }
}

/// Fixed owned timer entry; not an application handler registration surface.
/// # Safety
/// Only the SDK-owned asynchronous wrapper may call this after boot, with its
/// exact saved ABI state. Neither owned timer nor software service dispatch may
/// preempt another dispatch; fault entries must not enter this function. The
/// wrapper restores the interrupted context after this function returns.
#[doc(hidden)]
pub unsafe extern "C" fn timer_interrupt() {
    device::ack_timer();
    // SAFETY: caller supplies the owned, nonnested asynchronous dispatch context.
    unsafe { service::dispatch() };
}

/// Fixed owned software-interrupt entry.
/// # Safety
/// The same startup, ABI and nonnested-dispatch obligations as timer_interrupt
/// apply. Acknowledges only this source before traversing permanent services.
#[doc(hidden)]
pub unsafe extern "C" fn software_interrupt() {
    device::ack_software();
    // SAFETY: caller supplies the owned, nonnested asynchronous dispatch context.
    unsafe { service::dispatch() };
}

/// Owned dispatch epilogue for SDK thread-mode hook delivery (CALLBACK-001).
/// Not an application registration surface.
///
/// Since R4-01 it never grants the delivery token: no hook runs on an
/// interrupted thread's stack, so the owned epilogue always returns to the
/// interrupted context normally and the trampoline is never entered. The entry
/// stays, with its contract, because the owned assembly links it.
/// # Safety
/// Only the SDK-owned asynchronous wrappers may call this, after their dispatch
/// body returned, still in the owned nonnested dispatch context. A true result
/// would hand the caller the single delivery token, which the caller would then
/// have to honor by entering the owned thread-mode delivery trampoline on the
/// interrupted thread stack; this revision always returns false.
#[doc(hidden)]
pub unsafe fn delivery_begin() -> bool {
    service::begin_delivery()
}

/// Owned thread-mode delivery trampoline body. Delivers nothing (R4-01): the
/// trampoline is never entered while [`delivery_begin`] grants no token, and if
/// it were, a hook run there would run on the interrupted thread's stack.
/// # Safety
/// Only the owned trampoline may call this, in thread mode with global
/// interrupt delivery enabled and no SDK mask held, while it holds the token.
#[doc(hidden)]
pub unsafe fn delivery_run() {}

/// Owned delivery return-gate decision. Always false (R4-01): the caller must
/// restore the interrupted context.
/// # Safety
/// Only the owned return gate may call this, holding the delivery token, in a
/// context no owned dispatcher can preempt (M7 SVCall above dispatch priority;
/// RV32 with MIE clear). False releases the token, and the caller must restore
/// the interrupted context.
#[doc(hidden)]
pub unsafe fn delivery_continue() -> bool {
    service::continue_delivery()
}

/// Recompute the shared alarm after all state borrows and callbacks have ended.
/// No callback occurs during final inspection/programming. A kick racing a cycle
/// remains sticky, and a target already past after programming pends dispatch.
///
/// It reads the backend's own [`Platform::try_now`], not the element's guard,
/// and does what `decision::rearm` decides. On a reading, the rule as before.
/// On a failed read it pends only for a recorded request; otherwise it arms a
/// bounded retry from raw device ticks (`device::arm_retry`) and pends nothing.
/// If only the second read fails, the armed time stands and nothing more is
/// pended.
///
/// Why a failing clock does not storm the dispatch: every dispatch ends here,
/// and after a failed read this function pends again only for a request that
/// is recorded and that no dispatch has served yet (a dispatch clears it as it
/// serves the node). So while the clock keeps failing, a dispatch comes at most
/// once per retry interval (`device::arm_retry`), plus once per request or
/// thread-mode wake recorded from outside the failing cycle; none is pended
/// again by this function on its own. This rests on nothing in a failing cycle
/// recording a new request: a route's `clock_failed` sink notifies only its
/// transport's signal, which is no node's word, and the dispatch stores no
/// request for a `ClockFailed` plan (`decision::dispatched`). No loop here: at
/// most two reads, one decision, at most two pends and one arm.
fn rearm() {
    let gate = Exclusion::new();
    let _guard = gate.enter();
    let read = Native.try_now();
    let (service_due, requested) = service::next();
    match decision::rearm(read, requested, service_due, wait::next) {
        decision::Rearm::Arm { due, pend } => {
            if pend {
                device::pend();
            }
            device::arm(due);
            if decision::passed_after_arm(due, || Native.try_now()) {
                device::pend();
            }
        }
        decision::Rearm::Pend => device::pend(),
        decision::Rearm::Retry => device::arm_retry(),
    }
}
