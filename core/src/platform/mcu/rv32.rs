//! QEMU 9.0.2 SiFive E revB, hart0 M-mode: ACLINT MTIMER/MSWI at 32768Hz.
//! External aligned MMIO only. Device ownership belongs to the SDK-owned image.
use core::num::NonZeroU32;

pub(super) const BOARD: &str = "riscv32-sifive-e";
pub(super) const CLOCK_HZ: u32 = 32_768;
/// The bounded retry that `rearm` arms when its clock read fails and no request
/// is recorded: 327 `mtime` ticks, about 10 ms (9.98 ms) at 32768 Hz. Nonzero
/// by its type. A placeholder: its value, and whether a retry is armed at all,
/// belong to the deadline package (design question Q-3).
const CLOCK_RETRY: NonZeroU32 = match NonZeroU32::new(CLOCK_HZ / 100) {
    Some(ticks) => ticks,
    None => NonZeroU32::MIN,
};
const MSIP: usize = 0x0200_0000;
const CMP_LO: usize = 0x0200_4000;
const CMP_HI: usize = 0x0200_4004;
const TIME_LO: usize = 0x0200_bff8;
const TIME_HI: usize = 0x0200_bffc;
/// # Safety
/// addr is a fixed mapped aligned readable 32-bit ACLINT register outside Rust
/// allocations. Its read does not trap or modify Rust memory.
unsafe fn read(addr: usize) -> u32 {
    // SAFETY: caller supplies the nontrapping external register address, as
    // permitted by read_volatile's external-MMIO contract; no reference formed.
    unsafe { core::ptr::read_volatile(addr as *const u32) }
}
/// # Safety
/// addr is a fixed aligned writable ACLINT register outside Rust allocations;
/// caller owns its protocol and value cannot cause a trap or Rust-memory access.
unsafe fn write(addr: usize, value: u32) {
    // SAFETY: caller supplies a valid external register and nontrapping value.
    unsafe { core::ptr::write_volatile(addr as *mut u32, value) };
}
fn barrier() {
    // SAFETY: RV32IMAC M-mode supports fence; no pointers/stack operands and no
    // nomem/readonly promise permits device operations to cross the I/O fence.
    unsafe {
        core::arch::asm!("fence iorw, iorw", options(nostack));
    }
}
fn compare(value: u64) {
    // SAFETY: only owned aligned compare registers, no DMA pointer. Global mask
    // serializes this sequence. Low=max, high, low is the privileged-ISA RV32
    // sequence avoiding a transient compare below both old and new values.
    unsafe {
        write(CMP_LO, u32::MAX);
    }
    barrier();
    // SAFETY: same compare-register ownership; upper/lower truncations are the
    // intentional two halves of the initialized u64 device value.
    unsafe {
        write(CMP_HI, (value >> 32) as u32);
    }
    barrier();
    // SAFETY: final aligned low-half write completes the owned compare update.
    unsafe {
        write(CMP_LO, value as u32);
    }
    barrier();
}
/// # Safety
/// Called once by owned boot, global MIE clear, sole hart0 M-mode and exclusive
/// timer/software interrupt ownership. Enables individual sources only; global
/// interrupt delivery remains unchanged. No Rust memory is modified by devices.
pub(super) unsafe fn initialize() -> bool {
    compare(u64::MAX);
    // SAFETY: owned aligned MSIP register; zero acknowledges only software IRQ.
    unsafe { write(MSIP, 0) };
    // SAFETY: owned privileged CSR. Enables MSIE/MTIE, leaves global mstatus.MIE
    // unchanged. No memory/stack operands, no false nomem declaration.
    unsafe {
        core::arch::asm!("csrs mie, {mask}", mask = in(reg) 0x88_u32, options(nostack));
    }
    barrier();
    let enabled: u32;
    // SAFETY: M-mode read of mie initializes enabled; fixed CSR, no pointer.
    unsafe {
        core::arch::asm!("csrr {value}, mie", value = out(reg) enabled, options(nostack));
    }
    enabled & 0x88 == 0x88
}
fn ticks() -> u64 {
    loop {
        // SAFETY: fixed aligned readable 32-bit mtime halves; high/low/high
        // captures an actual instant without a read of a Rust AtomicU64.
        let (h, l, again) = unsafe { (read(TIME_HI), read(TIME_LO), read(TIME_HI)) };
        if h == again {
            return (u64::from(h) << 32) | u64::from(l);
        }
    }
}
/// The device clock in nanoseconds, or `None` when that does not fit `u64`.
pub(super) fn try_now_ns() -> Option<u64> {
    super::decision::rv32_ticks_to_ns(ticks())
}
/// The device clock in nanoseconds, saturating at `u64::MAX` as before: the
/// checked conversion, or `u64::MAX` where it overflows.
pub(super) fn now_ns() -> u64 {
    try_now_ns().unwrap_or(u64::MAX)
}
pub(super) fn pend() {
    // SAFETY: fixed aligned owned MSIP; one pends only the SDK software trap.
    unsafe { write(MSIP, 1) };
    barrier();
}
pub(super) fn ack_software() {
    // SAFETY: acknowledge only the entered software source, before callbacks.
    unsafe { write(MSIP, 0) };
    barrier();
}
pub(super) fn ack_timer() {
    compare(u64::MAX);
}
pub(super) fn arm(due: u64) {
    if due == u64::MAX {
        compare(u64::MAX);
        return;
    }
    let seconds = due / 1_000_000_000;
    let fraction = due % 1_000_000_000;
    let numerator = fraction * 32768;
    let target =
        seconds * 32768 + numerator / 1_000_000_000 + u64::from(numerator % 1_000_000_000 != 0);
    compare(target);
    if target <= ticks() {
        pend();
    }
}
/// Arms the bounded retry: `mtimecmp` at the raw `mtime` plus `CLOCK_RETRY`,
/// with no nanosecond conversion, through the existing `compare`. Under the
/// global mask, as `arm`. Saturating: at the end of the counter's range it
/// arms nothing, and the dispatch waits for a request instead of re-firing.
pub(super) fn arm_retry() {
    compare(ticks().saturating_add(u64::from(CLOCK_RETRY.get())));
}
pub(super) fn sleep() {
    // SAFETY: owned M-mode hart supports WFI. Individual source enables remain
    // set, so WFI observes pending interrupts even with global MIE clear. No
    // borrowed frame reference survives; caller restores its exact saved MIE.
    unsafe {
        core::arch::asm!("fence iorw, iorw", "wfi", options(nostack));
    }
}
