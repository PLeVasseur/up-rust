// SPDX-License-Identifier: Apache-2.0
//! Audited RAII transmit custody: minimal 2-method [`TxBacking`], [`PublishError`], and
//! auto-scrubbing [`TxEnvelope`].
#![deny(unsafe_op_in_unsafe_fn)]

use crate::custody::{CustodyRefused, Exposure, SettledCommitError};
use crate::frame::FrameLayout;
use crate::platform::{
    REFUSAL_FAILED_PRECONDITION, REFUSAL_INTERNAL, REFUSAL_INVALID_ARGUMENT, REFUSAL_OUT_OF_RANGE,
};
use crate::uninit::{volatile_zero_uninit, zero_init_uninit, SlotWriter, WriteError};
use core::fmt;
use core::mem::MaybeUninit;
use up_core::frame::PayloadSizing;
use up_core::{RefusalCode, RouteSetup, UCode, UStatusCode};

/// Failure returned by [`TxBacking::publish`], preserving the soundness boundary between
/// pre-exposure refusals and post-exposure or consumed handoffs.
///
/// * [`PublishError::NotExposed`]: no peer could observe the slot; [`TxEnvelope`] regains
///   `backing` and unconditionally volatile-scrubs all dirty bytes before dropping it.
/// * [`PublishError::ExposedOrConsumed`]: middleware accepted, exposed, or consumed the
///   handle; [`TxEnvelope`] NEVER touches or wipes the slot bytes.
#[must_use = "handle pre-exposure scrub or post-exposure uncertainty"]
pub enum PublishError<H> {
    /// Middleware never exposed the slot; `backing` remains exclusively owned for scrubbing.
    NotExposed {
        /// Non-success refusal code explaining why publication did not happen.
        code: RefusalCode,
        /// Returned transmit backing handle.
        backing: H,
    },
    /// Middleware exposed or consumed the slot handle; MUST NOT read or wipe slot memory.
    ///
    /// The `code` field retains the raw transport refusal code right next to `exposure` for
    /// logging and diagnostics; [`Self::code`] fails closed to [`RefusalCode::UNKNOWN`]
    /// whenever `exposure` is [`Exposure::Uncertain`]. Never use the raw `code` field for
    /// retry or slot-scrub decisions when `exposure` is [`Exposure::Uncertain`].
    ExposedOrConsumed {
        /// Raw non-success refusal code reported by middleware (diagnostics only under
        /// [`Exposure::Uncertain`]).
        code: RefusalCode,
        /// Whether peers may have observed the frame.
        exposure: Exposure,
    },
}

impl<H> PublishError<H> {
    /// Actionable non-success refusal code reported by publication.
    ///
    /// Fails closed to non-retryable [`RefusalCode::UNKNOWN`] whenever exposure is
    /// [`Exposure::Uncertain`], so callers checking `err.code().is_retryable()` can
    /// never treat an uncertain handoff as retryable. To inspect the raw middleware
    /// diagnostic code alongside `exposure` for logging or telemetry, match on the
    /// [`Self::ExposedOrConsumed`] fields directly.
    pub const fn code(&self) -> RefusalCode {
        match self {
            Self::NotExposed { code, .. }
            | Self::ExposedOrConsumed {
                code,
                exposure: Exposure::NotExposed,
            } => *code,
            Self::ExposedOrConsumed {
                exposure: Exposure::Uncertain,
                ..
            } => RefusalCode::UNKNOWN,
        }
    }

    /// Whether peers may have observed the frame.
    pub const fn exposure(&self) -> Exposure {
        match self {
            Self::NotExposed { .. } => Exposure::NotExposed,
            Self::ExposedOrConsumed { exposure, .. } => *exposure,
        }
    }

    /// Recover the exclusively owned transmit backing on [`Self::NotExposed`].
    #[must_use]
    pub fn into_backing(self) -> Option<H> {
        match self {
            Self::NotExposed { backing, .. } => Some(backing),
            Self::ExposedOrConsumed { .. } => None,
        }
    }
}

impl<H> fmt::Display for PublishError<H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let raw_code = match self {
            Self::NotExposed { code, .. } | Self::ExposedOrConsumed { code, .. } => *code,
        };
        write!(f, "publish refused with {}: {}", raw_code, self.exposure())
    }
}

impl<H> fmt::Debug for PublishError<H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotExposed { code, .. } => f
                .debug_struct("PublishError::NotExposed")
                .field("code", code)
                .finish_non_exhaustive(),
            Self::ExposedOrConsumed { code, exposure } => f
                .debug_struct("PublishError::ExposedOrConsumed")
                .field("code", code)
                .field("exposure", exposure)
                .finish(),
        }
    }
}

/// Minimal audited 2-method transmit backing.
///
/// Transport adapters isolate all transmit `unsafe` inside this single trait implementation
/// so 100% of transport state-machine logic compiles under `#![forbid(unsafe_code)]`.
///
/// # Safety
/// Implementers MUST uphold:
/// 1. Every call to [`Self::as_uninit_mut`] and [`Self::publish`] addresses the same logical
///    slot with a stable non-null base and fixed length. Until exposure or consumption, the
///    backing has exclusive writable custody of the full slot. All reborrows and moves,
///    including the backing returned by [`PublishError::NotExposed`], preserve every prior
///    write and its initialization unless explicitly overwritten through the exclusive view.
/// 2. [`Self::publish`] consumes `self` at most once after [`TxEnvelope::commit`] initializes
///    every byte in `[0..layout.slot_len())`:
///    - Return `Err(PublishError::NotExposed { code, backing })` ONLY when no peer can observe
///      the slot and `backing` remains exclusively writable for volatile scrubbing on drop.
///    - Return `Err(PublishError::ExposedOrConsumed { code, exposure })` whenever middleware
///      may have exposed or consumed the handle.
/// 3. Dropping an unpublished handle releases the slot only after cleanup. While the
///    envelope owns it, [`TxEnvelope::drop`] scrubs dirty bytes. On transfer into
///    [`Self::publish`], the implementation assumes the unwind obligations below.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `TxBacking`",
    note = "implement `unsafe trait TxBacking` on the exclusive transmit loan handle, or use `platform::SlotWrite` from `SpscSlotPool`"
)]
#[allow(unsafe_code)]
pub unsafe trait TxBacking: Sized {
    /// Borrowed context supplied only at publication time (e.g., `()` for `iceoryx2::SampleMut::send`,
    /// or a provider handle reference for 2-arg `up_lola_transport_send(provider, loan)`).
    type CommitCtx<'a>;

    /// Exclusive uninitialized byte view of the physical transmit slot.
    ///
    /// # Safety
    /// Callers MUST NOT write uninitialized bytes (`MaybeUninit::uninit()`) into any byte of the
    /// returned slice, even temporarily, because a backing such as `SlotWrite` may also expose
    /// safe initialized `&[u8]`/`&mut [u8]` views after this borrow ends or during unwinding.
    unsafe fn as_uninit_mut(&mut self) -> &mut [MaybeUninit<u8>];

    /// Finalize any out-of-band header from `layout` and hand the initialized slot to middleware.
    ///
    /// # Safety
    /// The caller must supply the layout for this same slot and initialize every byte
    /// of `0..layout.slot_len()` before invoking `publish`.
    ///
    /// From entry, the implementation MUST either settle ownership without unwinding or
    /// use an RAII guard to volatile-zero the entire unexposed slot on unwind before
    /// releasing storage. Returning [`PublishError::NotExposed`] transfers cleanup back to
    /// the envelope. Disarm cleanup at exposure or consumption. The publisher and its
    /// destructors MUST NEVER access exposed or consumed storage, even during unwind.
    ///
    /// # Errors
    /// [`PublishError::NotExposed`] if publication failed before peer exposure (returning `self`
    /// for automatic volatile scrubbing), or [`PublishError::ExposedOrConsumed`] if middleware
    /// exposed or consumed the handle.
    unsafe fn publish(
        self,
        layout: &FrameLayout,
        ctx: Self::CommitCtx<'_>,
    ) -> Result<(), PublishError<Self>>;
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum TxPhase {
    /// Opened; prefix/metadata/padding not yet initialized.
    Opened,
    /// Prefix, metadata, and alignment gap initialized; ready for payload fill (or absent-payload commit).
    PrefixReady,
    /// Payload initialized up to `payload_filled`; ready for commit.
    PayloadReady,
}

const fn pre_err(code: RefusalCode) -> SettledCommitError {
    settled_commit(code, Exposure::NotExposed)
}

const fn settled_commit(code: RefusalCode, exposure: Exposure) -> SettledCommitError {
    match SettledCommitError::new(UStatusCode::from_code(code.code()), exposure) {
        Some(err) => err,
        None => SettledCommitError::not_exposed(UStatusCode::from_code(UCode::Internal)),
    }
}

/// RAII transmit guard owning a physical [`TxBacking`] across open, prefix/metadata write,
/// payload fill, and publication.
///
/// Guarantees:
/// * **Pre-exposure scrub:** While this guard owns `H`, early return, error, or unwind
///   runs [`volatile_zero_uninit`] on dirty bytes before dropping `H`. This includes a
///   backing returned by [`PublishError::NotExposed`]. Once `H` moves into [`TxBacking::publish`],
///   the provider must settle ownership without unwinding or use an RAII guard to
///   volatile-zero the unexposed slot before releasing it on unwind.
/// * **Zero post-exposure wipe:** Neither `Ok(())` nor [`PublishError::ExposedOrConsumed`]
///   ever touches or wipes shared memory.
/// * **Zero uninitialized publication:** [`Self::commit`] enforces prefix initialization,
///   payload initialization for non-empty payloads, [`PayloadSizing`] rules, and full tail
///   zeroing before calling [`TxBacking::publish`].
#[must_use = "commit or drop the transmit envelope (drop volatile-scrubs)"]
pub struct TxEnvelope<H: TxBacking> {
    backing: Option<H>,
    layout: FrameLayout,
    sizing: PayloadSizing,
    phase: TxPhase,
    payload_filled: usize,
    dirty_end: usize,
}

impl<H: TxBacking> TxEnvelope<H> {
    /// Validate slot geometry against `setup` and wrap `backing` in an auto-scrubbing RAII
    /// transmit envelope.
    ///
    /// On refusal, returns [`CustodyRefused`] carrying `backing` intact without writing any bytes.
    ///
    /// # Errors
    /// [`CustodyRefused`] (`InvalidArgument`) when `backing`'s base address or length cannot
    /// satisfy `setup` and the requested prefix/metadata/payload extents.
    #[allow(unsafe_code)]
    pub fn open(
        mut backing: H,
        setup: &RouteSetup,
        prefix_len: usize,
        metadata_len: usize,
        payload_len: Option<usize>,
    ) -> Result<Self, CustodyRefused<RefusalCode, H>> {
        let (base_addr, slot_len) = {
            // SAFETY: Used only to inspect base address and length; zero uninitialized bytes written.
            let raw = unsafe { backing.as_uninit_mut() };
            (raw.as_ptr().addr(), raw.len())
        };
        let layout = match FrameLayout::open(
            setup,
            base_addr,
            slot_len,
            prefix_len,
            metadata_len,
            payload_len,
        ) {
            Ok(layout) => layout,
            Err(code) => return Err(CustodyRefused::from_refusal(code, backing)),
        };
        let (phase, dirty_end) = if prefix_len == 0 && metadata_len == 0 {
            let pad_end = layout.payload_offset();
            if pad_end > 0 {
                // SAFETY: Only initialized zero bytes are written into `0..pad_end`.
                let raw = unsafe { backing.as_uninit_mut() };
                if let Some(pad) = raw.get_mut(..pad_end) {
                    pad.fill(MaybeUninit::new(0));
                }
            }
            (TxPhase::PrefixReady, pad_end)
        } else {
            (TxPhase::Opened, 0)
        };
        Ok(Self {
            backing: Some(backing),
            layout,
            sizing: setup.sizing(),
            phase,
            payload_filled: 0,
            dirty_end,
        })
    }

    /// Validated physical frame layout pinned at [`Self::open`].
    pub const fn layout(&self) -> &FrameLayout {
        &self.layout
    }

    /// Payload sizing policy pinned at [`Self::open`].
    pub const fn sizing(&self) -> PayloadSizing {
        self.sizing
    }

    /// Initialize the in-band prefix and encoded metadata extents, then zero the runtime
    /// alignment gap between metadata and payload.
    ///
    /// On closure refusal, overrun, or unwind, any written prefix/metadata bytes are
    /// volatile-scrubbed immediately and the envelope remains in the unopened-prefix state
    /// (still auto-scrubbing on drop).
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if prefix was already initialized, `OutOfRange`
    /// on cursor overrun, `InvalidArgument` on backing mismatch, or `fill`'s refusal).
    #[allow(unsafe_code)]
    pub fn write_prefix<F>(&mut self, fill: F) -> Result<(), RefusalCode>
    where
        F: for<'a> FnOnce(&mut SlotWriter<'a>, &mut SlotWriter<'a>) -> Result<(), RefusalCode>,
    {
        if self.phase != TxPhase::Opened {
            return Err(REFUSAL_FAILED_PRECONDITION);
        }
        self.dirty_end = self.dirty_end.max(self.layout.payload_offset());
        let Some(backing) = self.backing.as_mut() else {
            return Err(REFUSAL_INTERNAL);
        };
        // SAFETY: `SlotWriter` and padding zeroing write only initialized bytes.
        let raw = unsafe { backing.as_uninit_mut() };
        let slices = self.layout.split_uninit_mut(raw)?;
        let mut prefix_w = SlotWriter::new(slices.prefix);
        let mut meta_w = SlotWriter::new(slices.meta);
        let result = fill(&mut prefix_w, &mut meta_w);
        if prefix_w.overrun().is_some() || meta_w.overrun().is_some() {
            return Err(REFUSAL_OUT_OF_RANGE);
        }
        result?;
        if let Err(err) = prefix_w.finish().and_then(|_| meta_w.finish()) {
            let dirty_len = self.layout.payload_offset();
            // SAFETY: Volatile scrubbing writes only initialized zero bytes.
            let raw = unsafe { backing.as_uninit_mut() };
            if let Some(dirty) = raw.get_mut(..dirty_len) {
                volatile_zero_uninit(dirty);
            }
            return Err(err);
        }
        slices.pad.fill(MaybeUninit::new(0));
        self.phase = TxPhase::PrefixReady;
        Ok(())
    }

    /// Convenience wrapper over [`Self::write_prefix`] when `prefix_len == 0` (e.g., out-of-band
    /// headers): copies `metadata` into the metadata extent and zeroes the alignment gap.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `prefix_len != 0` or `metadata.len()` disagrees
    /// with the opened metadata length; otherwise as for [`Self::write_prefix`]).
    pub fn write_metadata(&mut self, metadata: &[u8]) -> Result<(), RefusalCode> {
        if self.layout.prefix_len() != 0 || metadata.len() != self.layout.metadata_len() {
            return Err(REFUSAL_INVALID_ARGUMENT);
        }
        self.write_prefix(|_prefix, meta| meta.put_slice(metadata))
    }

    #[allow(unsafe_code)]
    fn prepare_payload_slice(&mut self) -> Result<(&mut [MaybeUninit<u8>], usize), RefusalCode> {
        if self.phase == TxPhase::Opened {
            return Err(REFUSAL_FAILED_PRECONDITION);
        }
        let Some(reserved_len) = self.layout.payload_len() else {
            return Err(REFUSAL_FAILED_PRECONDITION);
        };
        self.dirty_end = self.layout.slot_len();
        self.phase = TxPhase::PrefixReady;
        self.payload_filled = 0;

        let Some(backing) = self.backing.as_mut() else {
            return Err(REFUSAL_INTERNAL);
        };
        // SAFETY: Returned payload slice is populated only via `SlotWriter` or `zero_init_uninit`,
        // writing strictly initialized bytes.
        let raw = unsafe { backing.as_uninit_mut() };
        let slices = self.layout.split_uninit_mut(raw)?;
        let Some(payload) = slices.payload else {
            return Err(REFUSAL_INTERNAL);
        };
        Ok((payload, reserved_len))
    }

    /// Fill the reserved payload extent through a safe [`SlotWriter`] (supporting
    /// [`SlotWriter::backfill_prefix`] for single-pass E2E CRC sealing with zero pre-zeroing).
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if prefix is not ready or payload is absent,
    /// `OutOfRange` on cursor overrun, or `fill`'s refusal).
    pub fn fill_payload_writer<F>(&mut self, fill: F) -> Result<usize, RefusalCode>
    where
        F: for<'a> FnOnce(&mut SlotWriter<'a>) -> Result<(), RefusalCode>,
    {
        let (payload, _) = self.prepare_payload_slice()?;
        let written = SlotWriter::initialize_slice(payload, fill)?;
        self.payload_filled = written;
        self.phase = TxPhase::PayloadReady;
        Ok(written)
    }

    /// Fill the reserved payload extent through a safe [`SlotWriter`] with a typed `Result<R, E>`
    /// closure, returning `(written, value)` on success or [`WriteError<E>`] on refusal.
    ///
    /// # Errors
    /// [`WriteError::Refusal`] (`FailedPrecondition` if prefix is not ready or payload is absent,
    /// `OutOfRange` on cursor overrun, `InvalidArgument` on backing mismatch) or
    /// [`WriteError::Closure`] if `fill` returns `Err(e)`.
    pub fn fill_payload_writer_with<R, E, F>(
        &mut self,
        fill: F,
    ) -> Result<(usize, R), WriteError<E>>
    where
        F: for<'a> FnOnce(&mut SlotWriter<'a>) -> Result<R, E>,
    {
        let (payload, _) = self.prepare_payload_slice().map_err(WriteError::Refusal)?;
        let (written, value) = SlotWriter::write_into_uninit(payload, fill)?;
        self.payload_filled = written;
        self.phase = TxPhase::PayloadReady;
        Ok((written, value))
    }

    /// Volatile-zero the reserved payload extent to obtain an initialized `&mut [u8]` and pass
    /// it to `fill` (serving pre-zeroed slot fill callbacks with zero caller `unsafe`).
    ///
    /// # Errors
    /// [`RefusalCode`] (`FailedPrecondition` if prefix is not ready or payload is absent, or
    /// `InvalidArgument` on backing mismatch).
    pub fn fill_payload_zeroed<F>(&mut self, fill: F) -> Result<(), RefusalCode>
    where
        F: FnOnce(&mut [u8]),
    {
        let (payload, reserved_len) = self.prepare_payload_slice()?;
        let zeroed = zero_init_uninit(payload);
        fill(zeroed);
        self.payload_filled = reserved_len;
        self.phase = TxPhase::PayloadReady;
        Ok(())
    }

    /// Explicitly abort this transmit envelope, volatile-scrubbing all dirty bytes before
    /// dropping the underlying [`TxBacking`].
    pub fn abort(self) {
        drop(self);
    }

    /// Validate [`PayloadSizing`] rules using the sizing policy and payload fill length recorded
    /// on this envelope, finalize the prefix, and invoke [`TxBacking::publish`].
    ///
    /// # Errors
    /// [`SettledCommitError`] carrying the nonzero status code and exact [`Exposure`].
    pub fn commit_payload<F>(
        self,
        finalize_prefix: F,
        ctx: H::CommitCtx<'_>,
    ) -> Result<(), SettledCommitError>
    where
        F: FnOnce(&mut [u8], &FrameLayout),
    {
        let written = match self.layout.payload_len() {
            None => None,
            Some(0) => Some(0),
            Some(_) if self.phase == TxPhase::PayloadReady => Some(self.payload_filled),
            Some(_) => return Err(pre_err(REFUSAL_FAILED_PRECONDITION)),
        };
        self.commit_inner(written, finalize_prefix, ctx)
    }

    /// Validate [`PayloadSizing`] rules (including `Bounded` shortening), volatile-zero all
    /// unsent payload and unused tail bytes `[payload_offset + written .. slot_len)`, run
    /// `finalize_prefix` on the initialized prefix slice `[0..prefix_len)`, and invoke
    /// [`TxBacking::publish`].
    ///
    /// * On pre-exposure refusal (sizing mismatch, uninitialized payload, or
    ///   [`PublishError::NotExposed`]): volatile-scrubs all dirty slot bytes and drops `H`
    ///   before returning `Err` with [`Exposure::NotExposed`].
    /// * On [`PublishError::ExposedOrConsumed`]: NEVER touches or wipes slot bytes and
    ///   preserves the reported [`Exposure`].
    ///
    /// # Errors
    /// [`SettledCommitError`] carrying the nonzero status code and exact [`Exposure`].
    pub fn commit<F>(
        self,
        setup: &RouteSetup,
        written: Option<usize>,
        finalize_prefix: F,
        ctx: H::CommitCtx<'_>,
    ) -> Result<(), SettledCommitError>
    where
        F: FnOnce(&mut [u8], &FrameLayout),
    {
        if setup.sizing() != self.sizing {
            return Err(pre_err(REFUSAL_FAILED_PRECONDITION));
        }
        self.commit_inner(written, finalize_prefix, ctx)
    }

    #[allow(unsafe_code)]
    fn commit_inner<F>(
        mut self,
        written: Option<usize>,
        finalize_prefix: F,
        ctx: H::CommitCtx<'_>,
    ) -> Result<(), SettledCommitError>
    where
        F: FnOnce(&mut [u8], &FrameLayout),
    {
        if self.phase == TxPhase::Opened {
            return Err(pre_err(REFUSAL_FAILED_PRECONDITION));
        }
        let reserved_u32 = match self.layout.payload_len() {
            Some(n) => Some(u32::try_from(n).map_err(|_| pre_err(REFUSAL_INVALID_ARGUMENT))?),
            None => None,
        };
        let written_u32 = match written {
            Some(n) => Some(u32::try_from(n).map_err(|_| pre_err(REFUSAL_INVALID_ARGUMENT))?),
            None => None,
        };
        if !self.sizing.admits(reserved_u32, written_u32) {
            return Err(pre_err(REFUSAL_INVALID_ARGUMENT));
        }
        let Some(final_layout) = self.layout.shortened(written) else {
            return Err(pre_err(REFUSAL_INVALID_ARGUMENT));
        };
        let written_bytes = written.unwrap_or(0);
        if written_bytes > 0
            && (self.phase != TxPhase::PayloadReady || written_bytes > self.payload_filled)
        {
            return Err(pre_err(REFUSAL_FAILED_PRECONDITION));
        }

        self.dirty_end = final_layout.slot_len();
        {
            let Some(backing) = self.backing.as_mut() else {
                return Err(pre_err(REFUSAL_INTERNAL));
            };
            // SAFETY: Only volatile zeroing and initialized prefix updates are performed.
            let raw = unsafe { backing.as_uninit_mut() };
            let Some(active) = raw.get_mut(..final_layout.slot_len()) else {
                return Err(pre_err(REFUSAL_INTERNAL));
            };
            let Some(tail_start) = final_layout.payload_offset().checked_add(written_bytes) else {
                return Err(pre_err(REFUSAL_INTERNAL));
            };
            let Some(tail) = active.get_mut(tail_start..) else {
                return Err(pre_err(REFUSAL_INTERNAL));
            };
            volatile_zero_uninit(tail);

            let Some(prefix_raw) = active.get_mut(..final_layout.prefix_len()) else {
                return Err(pre_err(REFUSAL_INTERNAL));
            };
            let prefix_len = prefix_raw.len();
            // SAFETY: `prefix_raw` is non-null, aligned for `u8` (align 1), uniquely borrowed
            // within one live allocation, `prefix_len <= final_layout.slot_len() <= isize::MAX`,
            // and `self.phase != TxPhase::Opened` proves every byte in `0..prefix_len` was
            // initialized and preserved across moves by `TxBacking`.
            let prefix_init = unsafe {
                core::slice::from_raw_parts_mut(prefix_raw.as_mut_ptr().cast::<u8>(), prefix_len)
            };
            finalize_prefix(prefix_init, &final_layout);
        }

        let Some(backing) = self.backing.take() else {
            return Err(settled_commit(REFUSAL_INTERNAL, Exposure::NotExposed));
        };
        // SAFETY: TxBacking preserves the same exclusive base, length and initialization
        // across this move. Prefix, metadata, gap, written payload and zeroed tail cover
        // the slot. The provider now owns cleanup until it returns an unexposed backing.
        match unsafe { backing.publish(&final_layout, ctx) } {
            Ok(()) => Ok(()),
            Err(PublishError::NotExposed { code, backing }) => {
                self.backing = Some(backing);
                Err(settled_commit(code, Exposure::NotExposed))
            }
            Err(PublishError::ExposedOrConsumed { code, exposure }) => {
                Err(settled_commit(code, exposure))
            }
        }
    }
}

impl<H> TxEnvelope<H>
where
    H: for<'a> TxBacking<CommitCtx<'a> = ()>,
{
    /// Commit a prefixless envelope (`prefix_len == 0`, `CommitCtx<'_> = ()`) using the recorded
    /// payload fill length and pinned [`PayloadSizing`] policy.
    ///
    /// # Errors
    /// [`SettledCommitError`] (`FailedPrecondition` if `prefix_len != 0` or required extents are
    /// uninitialized; otherwise as for [`Self::commit`]).
    pub fn commit_no_prefix(self) -> Result<(), SettledCommitError> {
        if self.layout.prefix_len() != 0 {
            return Err(pre_err(REFUSAL_FAILED_PRECONDITION));
        }
        self.commit_payload(|_, _| {}, ())
    }
}

impl<H: TxBacking> Drop for TxEnvelope<H> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if let Some(ref mut backing) = self.backing {
            if self.dirty_end > 0 {
                // SAFETY: Drop scrub writes only initialized zero bytes.
                let raw = unsafe { backing.as_uninit_mut() };
                let len = self.dirty_end.min(raw.len());
                if let Some(dirty) = raw.get_mut(..len) {
                    volatile_zero_uninit(dirty);
                }
            }
        }
    }
}

impl<H: TxBacking> fmt::Debug for TxEnvelope<H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TxEnvelope")
            .field("layout", &self.layout)
            .field("sizing", &self.sizing)
            .field("phase", &self.phase)
            .field("payload_filled", &self.payload_filled)
            .finish_non_exhaustive()
    }
}

#[cfg(any(kani, test))]
mod publication {
    use super::*;
    use up_core::frame::AdmissionPath;
    use up_core::RouteDirection;

    #[repr(C, align(2))]
    struct OddSlot {
        offset: u8,
        bytes: [MaybeUninit<u8>; 4],
    }

    struct KaniTx<'a, const N: usize>(&'a mut [MaybeUninit<u8>; N]);

    #[allow(unsafe_code)]
    // SAFETY: The slot is exclusively borrowed and stable until refusal or publication.
    // The matching layout and fixed-size image make publication non-panicking. Only
    // initialized bytes are copied into the disjoint publication context.
    unsafe impl<const N: usize> TxBacking for KaniTx<'_, N> {
        type CommitCtx<'a> = (u8, &'a mut bool, &'a mut [u8; N]);

        unsafe fn as_uninit_mut(&mut self) -> &mut [MaybeUninit<u8>] {
            self.0
        }

        unsafe fn publish(
            self,
            layout: &FrameLayout,
            (mode, published, image): Self::CommitCtx<'_>,
        ) -> Result<(), PublishError<Self>> {
            assert_eq!(layout.slot_len(), N);
            let [a, b, c, d] = self.0.as_slice() else {
                return Err(PublishError::NotExposed {
                    code: REFUSAL_INVALID_ARGUMENT,
                    backing: self,
                });
            };
            // SAFETY: The caller initializes every byte of the four-byte slot before publication.
            let first = unsafe { a.assume_init() };
            // SAFETY: The publication contract includes the second byte.
            let second = unsafe { b.assume_init() };
            // SAFETY: The publication contract includes padding at the third byte.
            let third = unsafe { c.assume_init() };
            // SAFETY: The publication contract includes the final byte even on shortening.
            let fourth = unsafe { d.assume_init() };
            image.copy_from_slice(&[first, second, third, fourth]);
            match mode {
                1 => Err(PublishError::NotExposed {
                    code: REFUSAL_INVALID_ARGUMENT,
                    backing: self,
                }),
                2 => Err(PublishError::ExposedOrConsumed {
                    code: REFUSAL_FAILED_PRECONDITION,
                    exposure: Exposure::Uncertain,
                }),
                _ => {
                    *published = true;
                    Ok(())
                }
            }
        }
    }

    fn setup(align: u32) -> Result<RouteSetup, UStatusCode> {
        RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            align,
            4,
        )
        .map(|route| route.with_sizing(PayloadSizing::Bounded))
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    #[allow(unsafe_code)]
    fn kani_tx_envelope_lifecycle_scrub_and_shorten() {
        let scenario: u8 = kani::any();
        kani::assume(scenario <= 3);
        let payload: [u8; 4] = kani::any();
        let written: usize = kani::any();
        kani::assume(written <= 4);
        let route = kani_ok!(setup(1));
        let mut slot = [MaybeUninit::uninit(); 4];
        let mut published = false;
        let mut image = [0; 4];
        let backing = KaniTx(&mut slot);
        let backing = match TxEnvelope::open(backing, &route, 0, 0, Some(5)) {
            Err(refused) => {
                assert_eq!(refused.error(), REFUSAL_INVALID_ARGUMENT);
                refused.into_inner()
            }
            Ok(unexpected) => {
                drop(unexpected);
                assert!(false);
                return;
            }
        };
        let mut env = kani_ok!(TxEnvelope::open(backing, &route, 0, 0, Some(4)));
        assert_eq!(
            env.fill_payload_writer(move |writer| writer.put_slice(&payload)),
            Ok(4)
        );
        if scenario == 0 {
            env.abort();
        } else {
            let context = (scenario, &mut published, &mut image);
            let result = if written == 4 {
                env.commit_payload(|_, _| {}, context)
            } else {
                env.commit(&route, Some(written), |_, _| {}, context)
            };
            match scenario {
                1 => assert_eq!(kani_some!(result.err()).exposure(), Exposure::NotExposed),
                2 => assert_eq!(kani_some!(result.err()).exposure(), Exposure::Uncertain),
                _ => assert!(result.is_ok()),
            }
        }

        assert_eq!(published, scenario == 3);
        let [a, b, c, d] = &slot;
        let [p0, p1, p2, p3] = payload;
        let shortened = [
            if written > 0 { p0 } else { 0 },
            if written > 1 { p1 } else { 0 },
            if written > 2 { p2 } else { 0 },
            if written > 3 { p3 } else { 0 },
        ];
        if scenario != 0 {
            assert_eq!(image, shortened);
        }
        let [e0, e1, e2, e3] = if scenario < 2 { [0; 4] } else { shortened };
        // SAFETY: The writer initializes the first byte before abort or commit.
        assert_eq!(unsafe { a.assume_init() }, e0);
        // SAFETY: Abort and shortening overwrite the initialized second byte with zero.
        assert_eq!(unsafe { b.assume_init() }, e1);
        // SAFETY: The third byte is filled by the writer or scrubbed on refusal.
        assert_eq!(unsafe { c.assume_init() }, e2);
        // SAFETY: The fourth byte remains initialized even on early abort.
        assert_eq!(unsafe { d.assume_init() }, e3);
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_tx_envelope_prefix_gap_and_commit() {
        assert!(publish_with_gap(kani::any(), kani::any(), kani::any()).is_ok());
    }

    #[test]
    fn publishes_uninitialized_slot_with_misaligned_base() {
        assert!(publish_with_gap(0x31, 0x42, 0x53).is_ok());
    }

    fn publish_with_gap(prefix: u8, meta: u8, payload: u8) -> Result<(), UStatusCode> {
        let route = setup(2)?;
        let mut storage = OddSlot {
            offset: 0,
            bytes: [MaybeUninit::uninit(); 4],
        };
        let mut published = false;
        let mut image = [0; 4];
        let backing = KaniTx(&mut storage.bytes);
        let mut env =
            TxEnvelope::open(backing, &route, 1, 1, Some(1)).map_err(CustodyRefused::abandon)?;
        assert_eq!(env.layout().pad_len(), 1);
        assert_eq!(env.layout().payload_offset(), 3);
        assert_eq!(
            env.write_prefix(move |header, metadata| {
                header.put_u8(0)?;
                metadata.put_u8(meta)
            }),
            Ok(())
        );
        assert_eq!(
            env.fill_payload_writer(move |writer| writer.put_u8(payload)),
            Ok(1)
        );
        assert!(env
            .commit_payload(
                move |header, _| {
                    if let [byte] = header {
                        *byte = prefix;
                    }
                },
                (0, &mut published, &mut image)
            )
            .is_ok());
        assert!(published);
        assert_eq!(image, [prefix, meta, 0, payload]);
        Ok(())
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    #[allow(unsafe_code)]
    fn kani_tx_envelope_commit_refusals() {
        let kind: u8 = kani::any();
        kani::assume(kind <= 2);
        let route = kani_ok!(setup(1));
        let mut slot = [MaybeUninit::uninit(); 4];
        let mut published = false;
        let mut image = [0; 4];
        let backing = KaniTx(&mut slot);
        let mut env = kani_ok!(TxEnvelope::open(
            backing,
            &route,
            usize::from(kind == 0),
            0,
            Some(3)
        ));
        if kind == 2 {
            assert_eq!(
                env.fill_payload_writer(|writer| writer.put_u8(kani::any())),
                Ok(1)
            );
        }
        let result = env.commit(&route, Some(3), |_, _| {}, (0, &mut published, &mut image));
        let refusal = kani_some!(result.err());
        assert_eq!(refusal.exposure(), Exposure::NotExposed);
        assert!(!published);
        if kind == 2 {
            let [a, b, c, d] = &slot;
            // SAFETY: The rejected overclaim scrubs the full slot including the written byte.
            assert_eq!(unsafe { a.assume_init() }, 0);
            // SAFETY: The second byte lies within the fully scrubbed reservation.
            assert_eq!(unsafe { b.assume_init() }, 0);
            // SAFETY: The third byte lies within the fully scrubbed reservation.
            assert_eq!(unsafe { c.assume_init() }, 0);
            // SAFETY: The abort scrub covers the final tail byte too.
            assert_eq!(unsafe { d.assume_init() }, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::RevokeFence;
    use core::cell::UnsafeCell;
    use core::panic::AssertUnwindSafe;
    use core::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use up_core::frame::AdmissionPath;
    use up_core::RouteDirection;

    const MISALIGN: usize = 16;
    const SLOT_LEN: usize = 256;

    #[repr(C, align(128))]
    struct AlignedBuf([MaybeUninit<u8>; MISALIGN + SLOT_LEN]);

    #[derive(Copy, Clone, PartialEq, Eq)]
    enum FaultMode {
        None,
        NotExposed,
        UnwindBeforeExposure,
        UnwindAfterExposure,
        ExposedUncertain,
    }

    struct MockCell {
        buf: UnsafeCell<AlignedBuf>,
        aborted: AtomicBool,
        published: AtomicBool,
    }

    #[allow(unsafe_code)]
    // SAFETY: Exclusive TX access until `publish`, immutable inspection afterward.
    unsafe impl Send for MockCell {}
    #[allow(unsafe_code)]
    // SAFETY: Atomic flags and test-only post-TX reads never race.
    unsafe impl Sync for MockCell {}

    impl MockCell {
        fn new(sentinel: u8) -> Arc<Self> {
            Arc::new(Self {
                buf: UnsafeCell::new(AlignedBuf(
                    [MaybeUninit::new(sentinel); MISALIGN + SLOT_LEN],
                )),
                aborted: AtomicBool::new(false),
                published: AtomicBool::new(false),
            })
        }

        #[allow(unsafe_code)]
        fn inspect(&self) -> [u8; SLOT_LEN] {
            let mut out = [0u8; SLOT_LEN];
            // SAFETY: Called only after `MockTx` is dropped or published.
            let raw = unsafe { &(*self.buf.get()).0 };
            for (dst, cell) in out.iter_mut().zip(&raw[MISALIGN..]) {
                // SAFETY: Seeded with `sentinel` and written only with initialized bytes.
                *dst = unsafe { cell.assume_init() };
            }
            out
        }
    }

    struct MockTx {
        cell: Option<Arc<MockCell>>,
        fault: FaultMode,
        publishing: bool,
    }

    impl Drop for MockTx {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            if self.publishing && self.cell.is_some() {
                // SAFETY: Scrubbing writes only initialized zero bytes.
                volatile_zero_uninit(unsafe { self.as_uninit_mut() });
            }
            if let Some(cell) = self.cell.take() {
                cell.aborted.store(true, Ordering::SeqCst);
            }
        }
    }

    #[allow(unsafe_code)]
    // SAFETY: The exclusive slot stays in the same allocation. Drop scrubs on provider
    // unwind until custody returns to the envelope or taking the cell settles publication.
    unsafe impl TxBacking for MockTx {
        type CommitCtx<'a> = &'a RevokeFence;

        unsafe fn as_uninit_mut(&mut self) -> &mut [MaybeUninit<u8>] {
            let cell = self.cell.as_ref().expect("live cell");
            // SAFETY: Exclusive TX ownership prior to publication.
            let raw = unsafe { &mut (*cell.buf.get()).0 };
            &mut raw[MISALIGN..]
        }

        unsafe fn publish(
            mut self,
            _layout: &FrameLayout,
            fence: Self::CommitCtx<'_>,
        ) -> Result<(), PublishError<Self>> {
            self.publishing = true;
            let Ok(_active) = fence.try_enter() else {
                self.publishing = false;
                return Err(PublishError::NotExposed {
                    code: REFUSAL_FAILED_PRECONDITION,
                    backing: self,
                });
            };
            match self.fault {
                FaultMode::NotExposed => {
                    self.publishing = false;
                    Err(PublishError::NotExposed {
                        code: REFUSAL_INVALID_ARGUMENT,
                        backing: self,
                    })
                }
                FaultMode::UnwindBeforeExposure => {
                    std::panic::resume_unwind(std::boxed::Box::new("before exposure"))
                }
                FaultMode::ExposedUncertain => {
                    let _consumed = self.cell.take();
                    Err(PublishError::ExposedOrConsumed {
                        code: RefusalCode::from_code(UCode::Unavailable).expect("nonzero"),
                        exposure: Exposure::Uncertain,
                    })
                }
                FaultMode::None | FaultMode::UnwindAfterExposure => {
                    let cell = self.cell.take().expect("live cell");
                    cell.published.store(true, Ordering::SeqCst);
                    if self.fault == FaultMode::UnwindAfterExposure {
                        std::panic::resume_unwind(std::boxed::Box::new("after exposure"));
                    }
                    Ok(())
                }
            }
        }
    }

    fn route_setup(align: u32, sizing: PayloadSizing) -> RouteSetup {
        RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            align,
            128,
        )
        .expect("valid setup")
        .with_sizing(sizing)
    }

    fn mock_tx(cell: &Arc<MockCell>, fault: FaultMode) -> MockTx {
        MockTx {
            cell: Some(Arc::clone(cell)),
            fault,
            publishing: false,
        }
    }

    #[test]
    fn moving_envelope_preserves_slot_and_initialized_bytes() {
        fn prefix(mut env: TxEnvelope<MockTx>) -> TxEnvelope<MockTx> {
            env.write_prefix(|p, m| {
                p.put_slice(b"head")?;
                m.put_slice(b"meta")
            })
            .expect("prefix");
            env
        }
        fn payload(mut env: TxEnvelope<MockTx>) -> TxEnvelope<MockTx> {
            env.fill_payload_writer(|w| w.put_slice(b"data"))
                .expect("payload");
            env
        }
        let cell = MockCell::new(0xEE);
        let route = route_setup(64, PayloadSizing::Fixed);
        let opened =
            TxEnvelope::open(mock_tx(&cell, FaultMode::None), &route, 4, 4, Some(4)).expect("open");
        let offset = opened.layout().payload_offset();
        let ready = payload(prefix(opened));
        ready
            .commit_payload(|p, _| assert_eq!(p, b"head"), &RevokeFence::new())
            .expect("commit");
        let image = cell.inspect();
        assert_eq!(&image[..8], b"headmeta");
        assert_eq!(&image[offset..][..4], b"data");
    }

    #[test]
    fn publisher_unwind_scrubs_only_before_exposure() {
        let route = route_setup(64, PayloadSizing::Fixed);
        for fault in [
            FaultMode::UnwindBeforeExposure,
            FaultMode::UnwindAfterExposure,
        ] {
            let cell = MockCell::new(0xEE);
            let mut env =
                TxEnvelope::open(mock_tx(&cell, fault), &route, 0, 4, Some(4)).expect("open");
            let offset = env.layout().payload_offset();
            env.write_metadata(b"meta").expect("metadata");
            env.fill_payload_writer(|w| w.put_slice(b"data"))
                .expect("payload");
            let unwind = std::panic::catch_unwind(AssertUnwindSafe(|| {
                env.commit_payload(|_, _| {}, &RevokeFence::new())
            }));
            let panic = unwind.expect_err("publisher must unwind");
            let exposed = fault == FaultMode::UnwindAfterExposure;
            let stage = if exposed {
                "after exposure"
            } else {
                "before exposure"
            };
            assert_eq!(panic.downcast_ref::<&str>(), Some(&stage));
            assert_eq!(cell.published.load(Ordering::SeqCst), exposed);
            assert_eq!(cell.aborted.load(Ordering::SeqCst), !exposed);
            let image = cell.inspect();
            if exposed {
                assert_eq!(&image[..4], b"meta");
                assert_eq!(&image[offset..][..4], b"data");
            } else {
                assert_eq!(image, [0; SLOT_LEN]);
            }
        }
    }

    #[test]
    fn tx_envelope_commit_backfill_and_bounded_shortening() {
        let fence = RevokeFence::new();
        let setup = route_setup(128, PayloadSizing::Bounded);

        let cell = MockCell::new(0xEE);
        let mut env = TxEnvelope::open(mock_tx(&cell, FaultMode::None), &setup, 8, 10, Some(32))
            .expect("open");
        assert_eq!(env.layout().payload_offset(), 112);
        env.write_prefix(|p, m| {
            p.put_zeros(8)?;
            m.put_slice(b"meta-01234")
        })
        .expect("prefix");
        assert_eq!(
            env.fill_payload_writer_with(|w| -> Result<(), u16> {
                let _ = w.put_slice(b"sec");
                Err(0x1234)
            }),
            Err(WriteError::Closure(0x1234))
        );
        let (written, tag) = env
            .fill_payload_writer_with(|w| -> Result<u8, RefusalCode> {
                w.put_zeros(4)?;
                w.put_slice(b"payload")?;
                w.backfill_prefix(4, |hdr, body| {
                    hdr.copy_from_slice(&u32::try_from(body.len()).unwrap_or(0).to_le_bytes());
                    Ok(())
                })?;
                Ok(0x55)
            })
            .expect("writer");
        assert_eq!(written, 11);
        assert_eq!(tag, 0x55);
        env.commit_payload(
            |prefix, layout| {
                prefix[..4].copy_from_slice(b"HDR2");
                prefix[4..8].copy_from_slice(
                    &u32::try_from(layout.payload_offset())
                        .unwrap_or(0)
                        .to_le_bytes(),
                );
            },
            &fence,
        )
        .expect("commit");
        assert!(cell.published.load(Ordering::SeqCst));
        assert!(!cell.aborted.load(Ordering::SeqCst));
        let snap = cell.inspect();
        assert_eq!(&snap[..4], b"HDR2");
        assert_eq!(&snap[8..18], b"meta-01234");
        assert_eq!(&snap[116..123], b"payload");
        assert!(snap[123..].iter().all(|&b| b == 0));

        let cell2 = MockCell::new(0xDD);
        let setup64 = route_setup(64, PayloadSizing::Bounded);
        let mut env2 = TxEnvelope::open(mock_tx(&cell2, FaultMode::None), &setup64, 0, 8, Some(16))
            .expect("open");
        let off = env2.layout().payload_offset();
        env2.write_metadata(b"meta0002").expect("meta");
        env2.fill_payload_zeroed(|buf| {
            assert_eq!(buf, &[0u8; 16]);
            buf.copy_from_slice(b"KEEP_SECRET_TAIL");
        })
        .expect("zeroed");
        env2.commit(&setup64, Some(4), |_, _| {}, &fence)
            .expect("shortened");
        let snap2 = cell2.inspect();
        assert_eq!(&snap2[off..off + 4], b"KEEP");
        assert!(snap2[off + 4..].iter().all(|&b| b == 0));
    }

    #[test]
    fn tx_envelope_not_exposed_and_unwinds_scrub_while_exposed_remains_intact() {
        let fence = RevokeFence::new();
        let setup_bounded = route_setup(64, PayloadSizing::Bounded);
        let setup_fixed = route_setup(64, PayloadSizing::Fixed);

        let cell1 = MockCell::new(0xEE);
        let refused = TxEnvelope::open(
            mock_tx(&cell1, FaultMode::None),
            &setup_bounded,
            0,
            8,
            Some(SLOT_LEN + 1),
        )
        .expect_err("oversized");
        assert_eq!(refused.error(), REFUSAL_INVALID_ARGUMENT);
        let mut env =
            TxEnvelope::open(refused.into_inner(), &setup_bounded, 0, 12, Some(16)).expect("open");
        env.write_metadata(b"TOKEN_SECRET").expect("meta");
        env.abort();
        assert!(cell1.aborted.load(Ordering::SeqCst));
        assert!(cell1.inspect()[..48].iter().all(|&b| b == 0));

        let cell2 = MockCell::new(0xEE);
        let unwound = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut env = TxEnvelope::open(
                mock_tx(&cell2, FaultMode::None),
                &setup_bounded,
                0,
                8,
                Some(16),
            )
            .expect("open");
            env.write_metadata(b"SEC_META").expect("meta");
            let _ = env.fill_payload_writer_with(|w| -> Result<(), u16> {
                let _ = w.put_u8(0xDE);
                std::panic::resume_unwind(std::boxed::Box::new("payload panic"))
            });
        }));
        assert!(unwound.is_err());
        assert!(cell2.aborted.load(Ordering::SeqCst));
        assert!(cell2.inspect().iter().all(|&b| b == 0));

        let cell3 = MockCell::new(0xEE);
        let unwound3 = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut env = TxEnvelope::open(
                mock_tx(&cell3, FaultMode::None),
                &setup_bounded,
                8,
                8,
                Some(16),
            )
            .expect("open");
            env.write_prefix(|p, m| {
                p.put_zeros(8)?;
                m.put_slice(b"PANICHDR")
            })
            .expect("prefix");
            env.fill_payload_zeroed(|b| b.fill(0xFE)).expect("fill");
            let _ = env.commit(
                &setup_bounded,
                Some(16),
                |prefix, _| {
                    prefix[..4].copy_from_slice(b"PART");
                    std::panic::resume_unwind(std::boxed::Box::new("finalize panic"))
                },
                &fence,
            );
        }));
        assert!(unwound3.is_err());
        assert!(cell3.aborted.load(Ordering::SeqCst));
        assert!(cell3.inspect().iter().all(|&b| b == 0));

        let cell4 = MockCell::new(0xEE);
        let mut env4 = TxEnvelope::open(
            mock_tx(&cell4, FaultMode::None),
            &setup_fixed,
            0,
            8,
            Some(16),
        )
        .expect("open");
        env4.write_metadata(b"FIX_META").expect("meta");
        env4.fill_payload_zeroed(|b| b.fill(0x77)).expect("fill");
        let err4 = env4
            .commit(&setup_fixed, Some(8), |_, _| {}, &fence)
            .expect_err("fixed rejects shortening");
        assert_eq!(err4.exposure(), Exposure::NotExposed);
        assert!(cell4.aborted.load(Ordering::SeqCst));
        assert!(cell4.inspect().iter().all(|&b| b == 0));

        let cell5 = MockCell::new(0xEE);
        let mut env5 = TxEnvelope::open(
            mock_tx(&cell5, FaultMode::NotExposed),
            &setup_bounded,
            0,
            8,
            Some(16),
        )
        .expect("open");
        env5.write_metadata(b"PRE_FAIL").expect("meta");
        env5.fill_payload_zeroed(|b| b.copy_from_slice(b"0123456789ABCDEF"))
            .expect("fill");
        let err5 = env5
            .commit(&setup_bounded, Some(16), |_, _| {}, &fence)
            .expect_err("not exposed");
        assert_eq!(err5.exposure(), Exposure::NotExposed);
        assert!(cell5.aborted.load(Ordering::SeqCst));
        assert!(cell5.inspect().iter().all(|&b| b == 0));

        let cell6 = MockCell::new(0xEE);
        let mut env6 = TxEnvelope::open(
            mock_tx(&cell6, FaultMode::ExposedUncertain),
            &setup_bounded,
            0,
            8,
            Some(16),
        )
        .expect("open");
        let pay_off = env6.layout().payload_offset();
        env6.write_metadata(b"EXPOSED!").expect("meta");
        env6.fill_payload_zeroed(|b| b.copy_from_slice(b"DO_NOT_WIPE_ME!!"))
            .expect("fill");
        let err6 = env6
            .commit(&setup_bounded, Some(16), |_, _| {}, &fence)
            .expect_err("uncertain");
        assert_eq!(err6.exposure(), Exposure::Uncertain);
        assert!(!cell6.aborted.load(Ordering::SeqCst));
        let snap6 = cell6.inspect();
        assert_eq!(&snap6[..8], b"EXPOSED!");
        assert_eq!(&snap6[pay_off..pay_off + 16], b"DO_NOT_WIPE_ME!!");

        struct UnitTx<'a>(&'a mut [MaybeUninit<u8>], &'a mut bool);
        #[allow(unsafe_code)]
        // SAFETY: Moves preserve the exclusive slice. Publication only sets a disjoint flag.
        unsafe impl TxBacking for UnitTx<'_> {
            type CommitCtx<'a> = ();
            unsafe fn as_uninit_mut(&mut self) -> &mut [MaybeUninit<u8>] {
                self.0
            }
            unsafe fn publish(self, _: &FrameLayout, (): ()) -> Result<(), PublishError<Self>> {
                *self.1 = true;
                Ok(())
            }
        }
        let (mut raw8, mut sent8) = ([MaybeUninit::new(0xEE); 128], false);
        let mut env8 =
            TxEnvelope::open(UnitTx(&mut raw8, &mut sent8), &setup_bounded, 0, 0, Some(8))
                .expect("open");
        env8.fill_payload_writer(|w| w.put_slice(b"np"))
            .expect("fill");
        env8.commit_no_prefix().expect("commit_no_prefix");
        assert!(sent8);

        let pe_not = PublishError::NotExposed {
            code: REFUSAL_INVALID_ARGUMENT,
            backing: 99u32,
        };
        assert_eq!(pe_not.code(), REFUSAL_INVALID_ARGUMENT);
        assert_eq!(pe_not.exposure(), Exposure::NotExposed);
        assert!(!std::format!("{pe_not}").contains("99"));
        assert_eq!(pe_not.into_backing(), Some(99));
        let pe_exp: PublishError<u32> = PublishError::ExposedOrConsumed {
            code: RefusalCode::UNAVAILABLE,
            exposure: Exposure::Uncertain,
        };
        assert_eq!(pe_exp.code(), RefusalCode::UNKNOWN);
        assert!(!pe_exp.code().is_retryable());
        assert_eq!(pe_exp.exposure(), Exposure::Uncertain);
        assert!(matches!(
            pe_exp,
            PublishError::ExposedOrConsumed {
                code,
                exposure: Exposure::Uncertain,
            } if code == RefusalCode::UNAVAILABLE
        ));
        let pe_exp_display = std::format!("{pe_exp}");
        assert!(pe_exp_display.contains("UNAVAILABLE"));
        assert!(pe_exp_display.contains("may have seen"));
        assert_eq!(pe_exp.into_backing(), None);

        let pe_consumed_pre: PublishError<u32> = PublishError::ExposedOrConsumed {
            code: RefusalCode::UNAVAILABLE,
            exposure: Exposure::NotExposed,
        };
        assert_eq!(pe_consumed_pre.code(), RefusalCode::UNAVAILABLE);
        assert!(pe_consumed_pre.code().is_retryable());
        assert_eq!(pe_consumed_pre.exposure(), Exposure::NotExposed);
        assert_eq!(pe_consumed_pre.into_backing(), None);
    }
}
