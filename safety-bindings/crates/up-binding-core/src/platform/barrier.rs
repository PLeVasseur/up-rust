// SPDX-License-Identifier: Apache-2.0
#![deny(unsafe_op_in_unsafe_fn)]

use crate::platform::region::RegionDescriptor;
use crate::platform::REFUSAL_INVALID_ARGUMENT as INVALID;
use up_core::platform::PowerOfTwoAlign;
use up_core::RefusalCode;

const UNCACHEABLE_GRANULE: PowerOfTwoAlign = PowerOfTwoAlign::new(1).unwrap();

/// Explicit separation of inter-CPU memory ordering (`DMB`) from full device/MMIO
/// completion synchronization (`DSB SY`). A bare `compiler_fence` NEVER satisfies this trait.
///
/// For TX, clean payload and descriptor before the system barrier and MMIO doorbell.
/// For RX, prepare exclusive lines before arming the device. Synchronize the completion
/// descriptor and check its identity and status after IRQ, then issue the system barrier,
/// invalidate, issue `mmio_dsb_after_invalidate`, and acquire before reading. Quarantine
/// ambiguous completions.
///
/// # Safety
/// Implementers MUST emit real architecture-appropriate barrier instructions for the exact
/// deployment shareability domain and peripheral bus (verified via ELF disassembly on target):
/// * `cpu_acquire` / `cpu_release`: ARM/AArch64 `DMB ISH` (or proved equivalent); RV32 `fence r,rw` / `fence rw,w`; x86_64 acquire/release.
/// * `mmio_dsb_before_doorbell` / `mmio_dsb_after_irq` / `mmio_dsb_after_invalidate`: ARM/AArch64 **`DSB SY`**; RV32 `fence iorw,iorw`; x86_64 `mfence`.
#[allow(unsafe_code)]
pub unsafe trait HardwareBarrier {
    /// CPU-to-CPU acquire barrier following observation of a peer publication (`DMB`).
    fn cpu_acquire();
    /// CPU-to-CPU release barrier preceding publication to a peer (`DMB`).
    fn cpu_release();
    /// Full bus/system synchronization barrier after D-cache clean and descriptor stores,
    /// immediately before writing an MMIO TX doorbell (`DSB SY`).
    fn mmio_dsb_before_doorbell();
    /// Full bus/system synchronization barrier after observing hardware/DMA completion status,
    /// immediately before D-cache invalidation (`DSB SY`).
    fn mmio_dsb_after_irq();
    /// Full bus/system synchronization barrier completing D-cache invalidation before reading
    /// DMA payload bytes (`DSB SY`).
    fn mmio_dsb_after_invalidate();
}

/// Noncoherent DMA cache-line maintenance contract (`UPProtocol.Platform.Dma`).
///
/// Operations take `&self` so callers must hold an instance bound at setup to an attested
/// mapping and validated hardware granule. No ambient zero-arg no-op is permitted.
///
/// # Safety
/// Implementers MUST guarantee after setup:
/// 1. [`Self::line_bytes`] returns the real target D-cache granule matching the attested
///    mapping (e.g., `32`, `64`, or `128`), never silently assumed to be `64`.
/// 2. `clean_range` cleans every cache line intersecting `[ptr, ptr + len)` to point-of-coherency
///    for DMA reads; `len == 0` is a no-op.
/// 3. `invalidate_range` invalidates every cache line intersecting `[ptr, ptr + len)` and completes
///    invalidation with the required architecture barrier before returning; `len == 0` is a no-op.
#[allow(unsafe_code)]
pub unsafe trait CacheMaintenance {
    /// Validated target D-cache line size in bytes for this mapping.
    fn line_bytes(&self) -> PowerOfTwoAlign;

    /// Clean dirty CPU cache lines covering `[ptr, ptr + len)` before DMA TX handoff.
    ///
    /// # Safety
    /// Caller MUST own exclusive access to every rounded cache line covering `[ptr, ptr + len)`
    /// (`len == 0` is a no-op), `[ptr, ptr + len)` must not wrap and must lie within a valid
    /// mapped DMA region whose `stride % line_bytes().bytes() == 0`.
    unsafe fn clean_range(&self, ptr: *const u8, len: usize);

    /// Invalidate stale CPU cache lines covering `[ptr, ptr + len)` after confirmed DMA RX.
    ///
    /// # Safety
    /// Same line-ownership and validity preconditions as `clean_range`, PLUS no concurrent dirty
    /// CPU writes may share any rounded cache line with `[ptr, ptr + len)` (`lineDisjoint`).
    unsafe fn invalidate_range(&self, ptr: *mut u8, len: usize);
}

/// Setup-attested token for hardware-coherent or uncached mappings ONLY.
///
/// Replaces any ambient no-op cache marker: callers cannot construct `CoherentCacheToken`
/// without invoking [`Self::new_attested`] or [`Self::new_uncached_attested`] against a valid
/// [`RegionDescriptor`]. Never attest this token for noncoherent cached DMA, and never back
/// Rust byte-slice payload buffers with ARM Device memory (`nGnRnE`/`nGnRE`; use Normal
/// Non-Cacheable or Normal Write-Back memory attributes).
#[must_use]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct CoherentCacheToken {
    line: PowerOfTwoAlign,
}

impl CoherentCacheToken {
    /// Attest that the hardware bus and mapping described by `descriptor` provide full
    /// TX and RX cache coherency (or uncached attributes) with `descriptor.line()` granule.
    ///
    /// # Safety
    /// Whenever `descriptor.is_geometry_valid()` holds and `descriptor.line()` is `Some(_)`,
    /// caller MUST establish at system integration time that the device and memory attributes
    /// for `descriptor` require zero software cache-line clean or invalidate operations for
    /// either TX or RX, and that byte-slice payload buffers use Normal (never ARM Device) memory.
    /// Invalid descriptors or missing `line()` are rejected with `Err(InvalidArgument)` without
    /// constructing a token.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) if `descriptor.is_geometry_valid()` is false or
    /// `descriptor.line()` is `None`.
    #[allow(unsafe_code)]
    pub unsafe fn new_attested(descriptor: &RegionDescriptor) -> Result<Self, RefusalCode> {
        if !descriptor.is_geometry_valid() {
            return Err(INVALID);
        }
        let Some(line) = descriptor.line() else {
            return Err(INVALID);
        };
        Ok(Self { line })
    }

    /// Attest that the hardware target has no CPU D-cache (for example, Cortex-M4F) or maps
    /// `descriptor` as MPU/MMU Normal Non-Cacheable SRAM requiring zero software cache maintenance
    /// (`UPProtocol.Platform.Dma`, coherent/uncached granule `1` when `descriptor.line()` is `None`).
    ///
    /// # Safety
    /// Whenever `descriptor.is_geometry_valid()` holds, caller MUST establish at system
    /// integration time that `descriptor` refers to uncached Normal Non-Cacheable or
    /// hardware-coherent RAM (never ARM Device memory `nGnRnE`/`nGnRE` for byte-slice payload
    /// buffers) requiring zero software cache clean/invalidate operations. Invalid descriptors are
    /// rejected with `Err(InvalidArgument)` without constructing a token.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument`) if `descriptor.is_geometry_valid()` is false.
    #[allow(unsafe_code)]
    pub unsafe fn new_uncached_attested(
        descriptor: &RegionDescriptor,
    ) -> Result<Self, RefusalCode> {
        if !descriptor.is_geometry_valid() {
            return Err(INVALID);
        }
        let line = match descriptor.line() {
            Some(line) => line,
            None => UNCACHEABLE_GRANULE,
        };
        Ok(Self { line })
    }

    /// Validated cache-line granule bound to this coherent mapping token.
    #[must_use = "use the attested cache-line granule"]
    pub const fn line(&self) -> PowerOfTwoAlign {
        self.line
    }
}

#[allow(unsafe_code)]
// SAFETY: `CoherentCacheToken::new_attested` attests hardware coherency and a validated granule, so software maintenance is a no-op.
unsafe impl CacheMaintenance for CoherentCacheToken {
    fn line_bytes(&self) -> PowerOfTwoAlign {
        self.line
    }

    unsafe fn clean_range(&self, _ptr: *const u8, _len: usize) {}

    unsafe fn invalidate_range(&self, _ptr: *mut u8, _len: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(unsafe_code)]
    fn coherent_token_requires_valid_granule_and_preserves_line() -> Result<(), RefusalCode> {
        let align = PowerOfTwoAlign::new(32).ok_or(INVALID)?;
        let base_desc = RegionDescriptor::new(2, 32, 32, align);
        // SAFETY: Missing line causes immediate Err before constructing any token.
        let missing = unsafe { CoherentCacheToken::new_attested(&base_desc) };
        assert_eq!(missing, Err(INVALID));

        // SAFETY: Cacheless/MPU Normal Non-Cacheable local test descriptor (`line == None`).
        let uncached = unsafe { CoherentCacheToken::new_uncached_attested(&base_desc) }?;
        assert_eq!(uncached.line().bytes(), 1);
        assert_eq!(uncached.line_bytes().bytes(), 1);

        let desc = base_desc.with_line(Some(align));
        // SAFETY: Descriptor geometry and 32-byte granule are valid for local coherent RAM.
        let token = unsafe { CoherentCacheToken::new_attested(&desc) }?;
        assert_eq!(token.line(), align);
        assert_eq!(token.line_bytes(), align);
        // SAFETY: `new_uncached_attested` preserves an explicit `Some(line)` granule.
        let uncached_with_line = unsafe { CoherentCacheToken::new_uncached_attested(&desc) }?;
        assert_eq!(uncached_with_line.line(), align);

        #[repr(C, align(32))]
        struct Line([u8; 32]);
        let mut line = Line([9; 32]);
        let ptr = line.0.as_mut_ptr();
        // SAFETY: The local array owns the complete line and no device has access to it.
        unsafe { token.clean_range(ptr, 32) };
        // SAFETY: The local coherent line remains exclusively owned after the clean.
        unsafe { token.invalidate_range(ptr, 32) };
        assert_eq!(line.0, [9; 32]);
        Ok(())
    }
}
