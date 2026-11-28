//! Permanent SDK worker storage; creation and join are initialization operations.
//! No worker-owned borrow is shorter than `'static`. Forgetting a preparation
//! leaks a parked thread and its resources; it cannot invalidate its arguments.

use super::Platform;
#[cfg(any(
    test,
    all(target_os = "macos", target_pointer_width = "64"),
    all(
        target_os = "linux",
        target_env = "gnu",
        target_pointer_width = "64",
        any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "riscv64"
        )
    )
))]
use crate::platform::atomic::AtomicBool;
use crate::platform::atomic::{AtomicI32, AtomicPtr, AtomicU32, Ordering};
use crate::transport::mode::RuntimeCore;
use crate::transport::{DeadlineServiceEntry, TimingGap};

// These are SDK protocol tags, not operating-system ABI constants.
const PARKED: u32 = 0;
const ACTIVE: u32 = 1;
const CANCEL_INITIALIZATION: u32 = 2;
const RETAIN_FOREVER: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkerImplementation {
    #[cfg_attr(
        not(any(
            test,
            all(target_os = "macos", target_pointer_width = "64"),
            all(
                target_os = "linux",
                target_env = "gnu",
                target_pointer_width = "64",
                any(
                    target_arch = "x86_64",
                    target_arch = "aarch64",
                    target_arch = "riscv64"
                )
            )
        )),
        allow(
            dead_code,
            reason = "Catalog vocabulary on every target; only the pthread backend builds it"
        )
    )]
    PthreadV1,
}

// The catalog vocabulary includes other targets so a cross-target record can
// be refused; each concrete build constructs only its own clock variant.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClockImplementation {
    DarwinUptimeRaw,
    LinuxMonotonic,
}

/// Actual preparation observations, not a certificate for artifacts or timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PthreadObservation {
    pub(crate) implementation: WorkerImplementation,
    pub(crate) clock: ClockImplementation,
    pub(crate) stack_bytes: usize,
    pub(crate) scheduler_policy: i32,
    pub(crate) scheduler_priority: i32,
}

/// Backend-specific configuration, observed before runtime admission. MCU
/// evidence must not impersonate a pthread scheduler or per-thread stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkerObservation {
    Pthread(PthreadObservation),
    #[cfg(any(
        up_rust_native32_model = "cortex-m7-an500",
        up_rust_native32_model = "riscv32-sifive-e"
    ))]
    Mcu {
        board: &'static str,
        clock_hz: u32,
        stack_bytes: usize,
    },
}

/// Closed SDK-owned worker dispatch. No downstream safe implementation can
/// inject a worker or replace its permanent entry storage.
pub(crate) enum Worker {
    #[cfg_attr(
        not(any(
            all(target_os = "macos", target_pointer_width = "64"),
            all(
                target_os = "linux",
                target_env = "gnu",
                target_pointer_width = "64",
                any(
                    target_arch = "x86_64",
                    target_arch = "aarch64",
                    target_arch = "riscv64"
                )
            )
        )),
        allow(
            dead_code,
            reason = "Shared dispatch names it on every target; only the pthread backend builds it"
        )
    )]
    Pthread(PthreadWorker),
    #[cfg(any(
        up_rust_native32_model = "cortex-m7-an500",
        up_rust_native32_model = "riscv32-sifive-e"
    ))]
    Mcu(super::mcu::service::Worker),
}
impl Worker {
    pub(crate) fn observation(&self) -> WorkerObservation {
        match self {
            Self::Pthread(worker) => worker.observation(),
            #[cfg(any(
                up_rust_native32_model = "cortex-m7-an500",
                up_rust_native32_model = "riscv32-sifive-e"
            ))]
            Self::Mcu(worker) => worker.observation(),
        }
    }
    pub(crate) fn platform(&self) -> &'static dyn Platform {
        match self {
            Self::Pthread(worker) => worker.platform(),
            #[cfg(any(
                up_rust_native32_model = "cortex-m7-an500",
                up_rust_native32_model = "riscv32-sifive-e"
            ))]
            Self::Mcu(worker) => worker.platform(),
        }
    }
    pub(crate) fn activate(&mut self, entry: DeadlineServiceEntry) -> Result<(), TimingGap> {
        match self {
            Self::Pthread(worker) => worker.activate(entry),
            #[cfg(any(
                up_rust_native32_model = "cortex-m7-an500",
                up_rust_native32_model = "riscv32-sifive-e"
            ))]
            Self::Mcu(worker) => worker.activate(entry),
        }
    }
    pub(crate) fn commit(&mut self) {
        match self {
            Self::Pthread(worker) => worker.commit(),
            #[cfg(any(
                up_rust_native32_model = "cortex-m7-an500",
                up_rust_native32_model = "riscv32-sifive-e"
            ))]
            Self::Mcu(worker) => worker.commit(),
        }
    }
    pub(crate) fn cancel(&mut self) -> Result<(), TimingGap> {
        match self {
            Self::Pthread(worker) => worker.cancel(),
            #[cfg(any(
                up_rust_native32_model = "cortex-m7-an500",
                up_rust_native32_model = "riscv32-sifive-e"
            ))]
            Self::Mcu(worker) => worker.cancel(),
        }
    }
}

struct Control {
    // Safety invariant: published pointers derive from initialized static shared
    // RuntimeCore references; they are never replaced or reclaimed.
    core: AtomicPtr<RuntimeCore>,
    command: AtomicU32,
    #[cfg(any(
        test,
        all(target_os = "macos", target_pointer_width = "64"),
        all(
            target_os = "linux",
            target_env = "gnu",
            target_pointer_width = "64",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "riscv64"
            )
        )
    ))]
    ready: AtomicBool,
    #[cfg(any(
        test,
        all(target_os = "macos", target_pointer_width = "64"),
        all(
            target_os = "linux",
            target_env = "gnu",
            target_pointer_width = "64",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "riscv64"
            )
        )
    ))]
    init_error: AtomicI32,
    cleanup_error: AtomicI32,
    #[cfg(any(
        test,
        all(target_os = "macos", target_pointer_width = "64"),
        all(
            target_os = "linux",
            target_env = "gnu",
            target_pointer_width = "64",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "riscv64"
            )
        )
    ))]
    policy: AtomicI32,
    #[cfg(any(
        test,
        all(target_os = "macos", target_pointer_width = "64"),
        all(
            target_os = "linux",
            target_env = "gnu",
            target_pointer_width = "64",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "riscv64"
            )
        )
    ))]
    priority: AtomicI32,
    // Native constructor supplies the concrete SDK platform, never an open
    // callback supplied by an application. No lifetime is extended here.
    platform: &'static dyn Platform,
    // Test-only observation of the real worker, never a runtime admission token.
    #[cfg(test)]
    heap: WorkerHeapObservation,
}

#[cfg(test)]
struct WorkerHeapObservation {
    calibrated: AtomicBool,
    finished: AtomicU32,
    valid: AtomicBool,
    allocs: crate::platform::atomic::AtomicUsize,
    frees: crate::platform::atomic::AtomicUsize,
}

#[cfg(test)]
impl WorkerHeapObservation {
    fn new() -> Self {
        Self {
            calibrated: AtomicBool::new(false),
            finished: AtomicU32::new(0),
            valid: AtomicBool::new(false),
            allocs: crate::platform::atomic::AtomicUsize::new(0),
            frees: crate::platform::atomic::AtomicUsize::new(0),
        }
    }
}

impl Control {
    #[cfg(any(
        test,
        all(target_os = "macos", target_pointer_width = "64"),
        all(
            target_os = "linux",
            target_env = "gnu",
            target_pointer_width = "64",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "riscv64"
            )
        )
    ))]
    fn new(platform: &'static dyn Platform) -> Self {
        Self {
            core: AtomicPtr::new(core::ptr::null_mut()),
            command: AtomicU32::new(PARKED),
            ready: AtomicBool::new(false),
            init_error: AtomicI32::new(0),
            cleanup_error: AtomicI32::new(0),
            policy: AtomicI32::new(0),
            priority: AtomicI32::new(0),
            platform,
            #[cfg(test)]
            heap: WorkerHeapObservation::new(),
        }
    }

    /// # Safety-usable invariant
    /// Some is an initialized, permanently shared RuntimeCore. No reference is
    /// produced for a null/unpublished cell; no reset or mutable alias exists.
    fn core(&self) -> Option<&'static RuntimeCore> {
        let ptr = self.core.load(Ordering::Acquire);
        if ptr.is_null() {
            return None;
        }
        // SAFETY: Reference validity/aliasing and AtomicPtr Acquire require a
        // live aligned initialized pointee and shared access for the returned
        // lifetime. The field invariant and activate's static-reference input
        // supply these. Acquire observes its Release publication; no writer can
        // replace it or deallocate it and no callback intervenes. There is no
        // pointer arithmetic, metadata conversion or shorter borrow to extend.
        Some(unsafe { &*ptr })
    }

    fn command(&self, command: u32) {
        self.command.store(command, Ordering::Release);
        self.platform.wake_all(&self.command);
    }
}

/// Sole initialization owner of a pthread handle. No public constructor, Clone,
/// handle accessor, detach, cancellation syscall, or runtime destructor exists.
/// The resources referenced by the worker remain permanent even without Drop.
pub(crate) struct PthreadWorker {
    control: &'static Control,
    // Safety invariant: Some is the sole join capability from a successful
    // explicit-JOINABLE pthread_create. No detach/cancel/handle export or other
    // join capability exists; before activation that thread runs only SDK code.
    join: Option<Join>,
    observation: PthreadObservation,
    activated: bool,
    committed: bool,
}

/// # Invariants
/// Every value is the unique unjoined handle of one successfully created,
/// explicitly joinable pthread. No native handle is exported to safe callers;
/// it is consumed at most once, before its worker can execute an entrypoint.
enum Join {
    #[cfg(all(target_os = "macos", target_pointer_width = "64"))]
    Darwin(*mut core::ffi::c_void),
    #[cfg(all(
        target_os = "linux",
        target_env = "gnu",
        target_pointer_width = "64",
        any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "riscv64"
        )
    ))]
    Glibc(core::ffi::c_ulong),
}

impl PthreadWorker {
    pub(crate) fn observation(&self) -> WorkerObservation {
        WorkerObservation::Pthread(self.observation)
    }

    pub(crate) fn platform(&self) -> &'static dyn Platform {
        self.control.platform
    }

    /// Publishes only an initialized permanent entry. No OS thread is created.
    pub(crate) fn activate(&mut self, entry: DeadlineServiceEntry) -> Result<(), TimingGap> {
        if self.activated || self.control.command.load(Ordering::Acquire) != PARKED {
            return Err(TimingGap::WorkerActivationFailed);
        }
        let ptr = core::ptr::from_ref(entry.core()).cast_mut();
        self.control
            .core
            .compare_exchange(
                core::ptr::null_mut(),
                ptr,
                Ordering::Release,
                Ordering::Relaxed,
            )
            .map_err(|_| TimingGap::WorkerActivationFailed)?;
        // Set the irreversible phase before wake. Unwind/reentry cannot select
        // initialization join after a worker may have begun accessing the core.
        self.activated = true;
        self.control.command(ACTIVE);
        Ok(())
    }

    /// Called only after binding.start succeeds. The running thread, libc TCB,
    /// caller-owned stack and static control remain reserved until process exit.
    pub(crate) fn commit(&mut self) {
        self.committed = true;
    }

    /// Explicit initialization rollback. After activation, park permanently:
    /// returning from a pthread would run TLS teardown and potentially free.
    /// No memory lifetime or Rust soundness depends on successful cancellation.
    pub(crate) fn cancel(&mut self) -> Result<(), TimingGap> {
        if self.committed {
            return Ok(());
        }
        if self.activated {
            if let Some(core) = self.control.core() {
                core.shared.cancel_deadline_service();
            }
            self.control.command(RETAIN_FOREVER);
            // Retain the joinable OS resource. No pthread_join/detach/exit/free.
            self.join = None;
            return Ok(());
        }
        if let Some(join) = self.join.take() {
            self.control.command(CANCEL_INITIALIZATION);
            let code = join.finish();
            self.control.cleanup_error.store(code, Ordering::Release);
            if code != 0 {
                return Err(TimingGap::WorkerCleanupFailed(code));
            }
        }
        Ok(())
    }
}

impl Drop for PthreadWorker {
    fn drop(&mut self) {
        // An open PlatformInit can retain or drop an opaque preparation at any
        // time. Drop therefore NEVER joins/exits/frees, even before activation.
        // The SDK's private StartupWorker guard performs explicit initialization
        // rollback. An externally dropped/forgotten preparation retains resources.
        if !self.committed && (self.join.is_some() || self.activated) {
            if let Some(core) = self.control.core() {
                core.shared.cancel_deadline_service();
            }
            self.control.command(RETAIN_FOREVER);
        }
    }
}

impl Join {
    fn finish(self) -> i32 {
        match self {
            #[cfg(all(target_os = "macos", target_pointer_width = "64"))]
            Self::Darwin(thread) => {
                // SAFETY: the private, consumed Join is the only join capability
                // for a successful pthread_create with explicit JOINABLE attrs.
                // Worker calls this only before activation; the thread received
                // only Control and cannot acquire this handle or join itself.
                // No detach, other join or pthread_cancel is exposed. Null output
                // is permitted by POSIX pthread_join. Success ends OS ownership;
                // caller-owned static stack/control are deliberately not reclaimed.
                unsafe { native::pthread_join(thread, core::ptr::null_mut()) }
            }
            #[cfg(all(
                target_os = "linux",
                target_env = "gnu",
                target_pointer_width = "64",
                any(
                    target_arch = "x86_64",
                    target_arch = "aarch64",
                    target_arch = "riscv64"
                )
            ))]
            Self::Glibc(thread) => {
                // SAFETY: identical unique, joinable, non-self handle invariant
                // as Darwin above; glibc's pthread_t is c_ulong, not a pointer.
                unsafe { native::pthread_join(thread, core::ptr::null_mut()) }
            }
        }
    }
}

#[cfg(any(
    all(target_os = "macos", target_pointer_width = "64"),
    all(
        target_os = "linux",
        target_env = "gnu",
        target_pointer_width = "64",
        any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "riscv64"
        )
    )
))]
#[path = "pthread.rs"]
mod native;

#[cfg(any(
    all(target_os = "macos", target_pointer_width = "64"),
    all(
        target_os = "linux",
        target_env = "gnu",
        target_pointer_width = "64",
        any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "riscv64"
        )
    )
))]
#[allow(
    clippy::result_large_err,
    reason = "Setup-only; StartupError keeps its diagnosis inline because the core has no allocator"
)]
pub(crate) fn prepare(
    memory: &crate::memory::StartupMemory,
    native: &'static crate::platform::NativeInit,
    _signal: &'static crate::signal::Signal,
) -> Result<Worker, crate::transport::error::StartupError> {
    native::prepare(memory, native).map(Worker::Pthread)
}

#[cfg(test)]
#[path = "prepared_tests.rs"]
mod tests;

#[cfg(any(
    up_rust_native32_model = "cortex-m7-an500",
    up_rust_native32_model = "riscv32-sifive-e"
))]
pub(crate) fn prepare(
    memory: &crate::memory::StartupMemory,
    native: &'static crate::platform::NativeInit,
    signal: &'static crate::signal::Signal,
) -> Result<Worker, crate::transport::error::StartupError> {
    super::mcu::service::prepare(memory, native, signal).map(Worker::Mcu)
}
