//! QEMU 9.0.2 MPS2 AN500: 25MHz FPGAIO clock and CMSDK Timer0 (IRQ8).
//! Fixed board MMIO is outside Rust allocations; no reference is formed to it.
//! The mandatory SDK image owns these registers and privileged execution.
use core::num::NonZeroU32;

pub(super) const BOARD: &str = "cortex-m7-an500";
pub(super) const CLOCK_HZ: u32 = 25_000_000;
/// The bounded retry that `rearm` arms when its clock read fails and no request
/// is recorded: 250_000 Timer0 ticks, 10 ms at 25 MHz. Nonzero by its type.
/// A placeholder: its value, and whether a retry is armed at all, belong to the
/// deadline package (design question Q-3).
const CLOCK_RETRY: NonZeroU32 = match NonZeroU32::new(CLOCK_HZ / 100) {
    Some(ticks) => ticks,
    None => NonZeroU32::MIN,
};
const COUNTER: usize = 0x4002_8018;
const PRESCALE: usize = 0x4002_801c;
const PSCNTR: usize = 0x4002_8020;
const P: u32 = 0xffff_fffe;
const CTRL: usize = 0x4000_0000;
const VALUE: usize = 0x4000_0004;
const RELOAD: usize = 0x4000_0008;
const STATUS: usize = 0x4000_000c;
const ICSR: usize = 0xe000_ed04;
const NVIC_ENABLE: usize = 0xe000_e100;
const NVIC_PRIORITY8: usize = 0xe000_e408;
const SHPR3: usize = 0xe000_ed20;
/// SVCall priority (bits 31:24): the owned delivery return gate (CALLBACK-001),
/// unreachable since R4-01 because `delivery_begin` never grants the token.
const SHPR2: usize = 0xe000_ed1c;

/// # Safety
/// addr must be a mapped, aligned, readable 32-bit register in the exact AN500
/// image, outside Rust allocations. The device read must not trap or mutate
/// Rust-owned memory. Returns the register value; does not create a reference.
unsafe fn read(addr: usize) -> u32 {
    // SAFETY: caller supplies fixed aligned nontrapping external register;
    // read_volatile's external-MMIO contract permits the integer-derived pointer.
    unsafe { core::ptr::read_volatile(addr as *const u32) }
}
/// # Safety
/// addr must be a mapped aligned writable 32-bit AN500 register outside Rust
/// allocations. Caller owns this register/protocol; value must not cause device
/// access to Rust memory or a trap. Performs one write, retaining no pointer.
unsafe fn write(addr: usize, value: u32) {
    // SAFETY: fixed external-MMIO address and nontrapping value supplied by caller.
    unsafe { core::ptr::write_volatile(addr as *mut u32, value) };
}
fn barrier() {
    // SAFETY: privileged M7 supports DSB/ISB; no operand or stack access. No
    // nomem/readonly option permits device/ordinary accesses to cross this point.
    unsafe {
        core::arch::asm!("dsb sy", "isb sy", options(nostack, preserves_flags));
    }
}
/// # Safety
/// Called once by owned boot with interrupts masked and exclusive timer/clock/
/// vector ownership. Configures clock, one-shot alarm and equal IRQ priorities;
/// leaves global interrupt delivery masked. No Rust storage is accessed by MMIO.
pub(super) unsafe fn initialize() -> bool {
    // SAFETY: the caller owns the listed aligned fixed device registers before
    // interrupt delivery. Values select timer/clock and NVIC configuration only.
    unsafe {
        write(CTRL, 0);
        write(RELOAD, 0);
        write(STATUS, 1);
        write(PRESCALE, P);
        write(PSCNTR, P);
        write(COUNTER, 0);
        let p8 = read(NVIC_PRIORITY8);
        write(NVIC_PRIORITY8, (p8 & !0xff) | 0x80);
        let shpr3 = read(SHPR3);
        write(SHPR3, (shpr3 & !(0xff << 16)) | (0x80 << 16));
        // SVCall priority 0: the owned delivery gate preempts, and cannot be
        // preempted by, the equal 0x80 Timer0/PendSV dispatch priority.
        let shpr2 = read(SHPR2);
        write(SHPR2, shpr2 & !(0xff << 24));
        write(NVIC_ENABLE, 1 << 8);
    }
    barrier();
    // SAFETY: fixed readable registers, no side effect on Rust storage. Readback
    // verifies the selected clock divisor, enables, equal encoded dispatch
    // priorities and an SVCall priority strictly above (numerically below) them.
    unsafe {
        read(PRESCALE) == P
            && read(NVIC_ENABLE) & (1 << 8) != 0
            && read(NVIC_PRIORITY8) & 0xff == read(SHPR3) >> 16 & 0xff
            && read(SHPR2) >> 24 < read(SHPR3) >> 16 & 0xff
    }
}
fn ticks() -> u64 {
    loop {
        // SAFETY: fixed aligned FPGAIO registers, readable even before enabled;
        // no pointer arithmetic or Rust allocation touched by device reads.
        let (h, l, again) = unsafe { (read(COUNTER), read(PSCNTR), read(COUNTER)) };
        if h == again {
            return u64::from(h) * u64::from(P + 1) + u64::from(P.saturating_sub(l));
        }
    }
}
/// The device clock in nanoseconds, or `None` when that does not fit `u64`.
pub(super) fn try_now_ns() -> Option<u64> {
    super::decision::m7_ticks_to_ns(ticks())
}
/// The device clock in nanoseconds, saturating at `u64::MAX` as before: the
/// checked conversion, or `u64::MAX` where it overflows.
pub(super) fn now_ns() -> u64 {
    try_now_ns().unwrap_or(u64::MAX)
}
pub(super) fn pend() {
    // SAFETY: fixed aligned ICSR supports write-one PendSV set, changes only
    // owned exception pending state; no read-modify-write can erase other kicks.
    unsafe { write(ICSR, 1 << 28) };
    barrier();
}
pub(super) fn ack_timer() {
    // SAFETY: owned timer registers; disable and acknowledge only Timer0 at
    // handler entry, never PendSV. All values are defined by CMSDK's register ABI.
    unsafe {
        write(CTRL, 0);
        write(STATUS, 1);
    }
    barrier();
}
pub(super) fn ack_software() { /* exception entry consumes this PendSV instance */
}
pub(super) fn arm(due: u64) {
    // SAFETY: owned Timer0, aligned writable control register. Calls are under
    // the global mask; timer programming cannot overlap another programming.
    unsafe { write(CTRL, 0) };
    if due == u64::MAX {
        return;
    }
    let target = due / 40 + u64::from(due % 40 != 0);
    let delta = target.saturating_sub(ticks());
    // A zero delta (the target already reached) pends instead of arming. A
    // nonzero delta is capped at u32::MAX, so it stays nonzero.
    let Some(value) = NonZeroU32::new(delta.min(u64::from(u32::MAX)) as u32) else {
        pend();
        return;
    };
    one_shot(value);
}
/// Arms the bounded retry: the Timer0 one-shot `CLOCK_RETRY` ticks from now,
/// from raw ticks, with no clock read and no nanosecond conversion. Under the
/// global mask, as `arm`. It replaces any alarm programmed earlier: writing
/// VALUE restarts the count (CMSDK timer register ABI; not run on hardware or
/// an emulator here). If an earlier alarm expires during the writes, it pends
/// one more dispatch, which ends in `rearm` again.
pub(super) fn arm_retry() {
    one_shot(CLOCK_RETRY);
}
/// Programs Timer0 as a one-shot that fires `count` ticks after this call: the
/// block `arm` programmed, moved here so that `arm` and `arm_retry` share it.
/// Called only by those two, under the global mask.
fn one_shot(count: NonZeroU32) {
    // SAFETY: owned Timer0 registers, fixed aligned and writable. Nonzero
    // VALUE (by its type) and zero RELOAD select the reviewed one-shot. No
    // DMA/memory address is supplied; long targets use later timer relays.
    // Both callers run under the global mask, so programming cannot overlap.
    unsafe {
        write(RELOAD, 0);
        write(VALUE, count.get());
        write(CTRL, 1 | 8);
    }
    barrier();
}
pub(super) fn sleep() {
    // SAFETY: owned privileged single-core M7; DSB/WFI use no Rust pointers.
    // PRIMASK remains set; individually enabled pending IRQs can wake WFI. The
    // caller restores its saved PRIMASK immediately after this returns.
    unsafe {
        core::arch::asm!("dsb sy", "wfi", options(nostack, preserves_flags));
    }
}
