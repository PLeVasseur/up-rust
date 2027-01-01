// SPDX-License-Identifier: Apache-2.0
//! Bare-metal `up-elf-check` audit probe for clean-room `up-binding-core` (`SpscSlotPool::try_split`,
//! `SlotWrite: TxBacking`, `TxEnvelope`, `SlotRead: RxBacking`, `RxPin`, `ZeroizeOnDrop`,
//! `ScrubRef`, `Scrubbing`, `WireCodec`/`WireEnvelope` slot framing, `MappedArena`,
//! `AtomicMappedArena`, `SpscRing`, `SeqLockCopy`, `PortableCounter64`, `RevokeFence`,
//! `PinnedForeignOwner`, `StaticOnce`, `TeardownBarriers`).
//!
//! All static storage is `.bss` (`0 B .data`), worst-case stack + IRQ `<= 4,096 B` across all 5
//! bare-metal ISAs, zero `core::fmt`, zero `core::panicking`, zero soft-div/soft-float symbols.
#![deny(unsafe_op_in_unsafe_fn)]

use core::cell::UnsafeCell;
use core::hint::black_box;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::ptr::NonNull;
use core::sync::atomic::AtomicU8;

use up_binding_core::platform::{
    Align8, AtomicMappedArena, CoherentCacheToken, MappedArena, PinnedForeignOwner,
    PortableCounter64, RegionDescriptor, RevokeFence, RxBacking, RxPin, SeqLockCopy, SlotWriter,
    SpscRing, SpscSlotPool, StaticOnce, TeardownBarriers, ALIGN_32, ALIGN_64, ALIGN_8,
};
use up_binding_core::{
    Clearable, CustodyRefused, FrameLayout, ResultCustodyExt, ScrubRef, Scrubbing, Snapshot,
    WriterTrust, ZeroizeOnDrop,
};
use up_core::attributes::TokenBuf;
use up_core::frame::AdmissionPath;
use up_core::platform::PowerOfTwoAlign;
use up_core::profiles::{LargeTokenAttributes, LargeTokenFrame};
use up_core::uuid::SafetySeed74;
use up_core::wire::{NoEnvelope, WireCodec, WireEnvelope};
use up_core::{
    route_setup, RefusalCode, RouteDirection, RouteSetup, UCode, UStatusCode, WireFormatId,
};

static PROBE_POOL: SpscSlotPool<2, 64, Align8> = SpscSlotPool::new();
static PROBE_OWNER: PinnedForeignOwner<SpscSlotPool<2, 64, Align8>> =
    PinnedForeignOwner::new_uninitialized();
static PROBE_ONCE: StaticOnce<[u8; 32]> = StaticOnce::new([0u8; 32]);
static PROBE_LARGE_ATTRS: StaticOnce<LargeTokenAttributes> =
    StaticOnce::new(LargeTokenAttributes::EMPTY);
static PROBE_LARGE_FRAME: StaticOnce<LargeTokenFrame> = StaticOnce::new(LargeTokenFrame::EMPTY);
static PROBE_ATOMIC_BACKING: [AtomicU8; 16] = [
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
];

const PROBE_INVALID: RefusalCode = RefusalCode::from_code(UCode::InvalidArgument).unwrap();
const PROBE_SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 32);

struct U32BeCodec;

impl WireCodec for U32BeCodec {
    type Message = u32;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(1)
    }

    fn encode(&self, msg: &u32, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let Some(dst) = out.get_mut(..4) else {
            return Err(UStatusCode::RESOURCE_EXHAUSTED);
        };
        dst.copy_from_slice(&msg.to_be_bytes());
        Ok(4)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut u32) -> Result<(), UStatusCode> {
        let [a, b, c, d] = *bytes else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        *out = u32::from_be_bytes([a, b, c, d]);
        Ok(())
    }
}

struct XorTagEnvelope;

impl WireEnvelope for XorTagEnvelope {
    fn header_len(&self) -> usize {
        1
    }

    fn trailer_len(&self) -> usize {
        1
    }

    fn seal(
        &self,
        header: &mut [u8],
        payload: &[u8],
        trailer: &mut [u8],
    ) -> Result<(), UStatusCode> {
        let [h0] = header else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let [t0] = trailer else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        *h0 = 0xA5;
        let mut xor = 0xA5u8;
        for &b in payload {
            xor ^= b;
        }
        *t0 = xor;
        Ok(())
    }

    fn verify<'a>(&self, frame: &'a [u8]) -> Result<&'a [u8], UStatusCode> {
        if frame.len() < 2 {
            return Err(UStatusCode::INVALID_ARGUMENT);
        }
        let Some(&h0) = frame.first() else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        if h0 != 0xA5 {
            return Err(UStatusCode::DATA_LOSS);
        }
        let Some((&tag, rest)) = frame.split_last() else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let Some((_, body)) = rest.split_first() else {
            return Err(UStatusCode::INVALID_ARGUMENT);
        };
        let mut xor = h0;
        for &b in body {
            xor ^= b;
        }
        if xor != tag {
            return Err(UStatusCode::DATA_LOSS);
        }
        Ok(body)
    }
}

struct Device(u32);
impl Drop for Device {
    fn drop(&mut self) {
        black_box(self.0);
    }
}

struct ProbeRxLoan<'a> {
    bytes: &'a [u8; 8],
    returns: &'a mut u32,
}

// SAFETY: Slot zero borrows eight initialized immutable bytes at byte alignment; Drop writes only
// to the disjoint return counter.
unsafe impl RxBacking for ProbeRxLoan<'_> {
    #[inline]
    fn payload_align(&self) -> PowerOfTwoAlign {
        PowerOfTwoAlign::ONE
    }

    #[inline]
    fn payload(&self) -> Option<&[u8]> {
        Some(self.bytes)
    }

    #[inline]
    fn region_slot(&self) -> Option<(&RegionDescriptor, u32)> {
        const SLOT: RegionDescriptor = RegionDescriptor::new(1, 8, 8, PowerOfTwoAlign::ONE);
        Some((&SLOT, 0))
    }
}

impl Drop for ProbeRxLoan<'_> {
    #[inline]
    fn drop(&mut self) {
        *self.returns = self.returns.wrapping_add(1);
    }
}

#[repr(C, align(4))]
struct ProbeTx {
    data: [MaybeUninit<u8>; 8],
    started: bool,
    committed: bool,
    written: usize,
}

impl ProbeTx {
    fn initialize(
        &mut self,
        fill: impl FnOnce(&mut SlotWriter<'_>) -> Result<(), RefusalCode>,
    ) -> Result<usize, RefusalCode> {
        if self.started {
            return Err(PROBE_INVALID);
        }
        self.started = true;
        self.written = SlotWriter::initialize_slice(&mut self.data, fill)?;
        self.committed = true;
        Ok(self.written)
    }

    fn abort(&mut self) -> Result<(), RefusalCode> {
        if self.committed {
            return Err(PROBE_INVALID);
        }
        self.started = true;
        self.data.fill(MaybeUninit::new(0));
        Ok(())
    }
}

#[no_mangle]
#[inline(never)]
pub fn audit_rx(bytes: &[u8; 8], returns: &mut u32) -> u8 {
    let Ok(pin) = RxPin::try_new(ProbeRxLoan { bytes, returns }) else {
        return 0;
    };
    let byte = pin.payload().and_then(|s| s.first()).copied().unwrap_or(0);
    drop(pin);
    byte
}

#[no_mangle]
#[inline(never)]
pub fn audit_spsc_pool_and_tx_backing(seed: u32) -> u32 {
    let mut acc = u32::from(
        black_box(WriterTrust::Unrestricted)
            .admission_path()
            .is_err(),
    );
    let Ok(path) = black_box(WriterTrust::TrustedSealed).admission_path() else {
        return acc;
    };
    let Ok(setup) = RouteSetup::new(path, RouteDirection::Bidirectional, black_box(8), 32) else {
        return acc;
    };

    // 1. SpscSlotPool::try_split + SlotWrite: TxBacking + TxEnvelope + RxPin
    if let Ok((mut tx, mut rx)) = PROBE_POOL.try_split() {
        acc ^= u32::from(PROBE_POOL.try_split().is_err());
        if let Ok(slot) = tx.try_claim() {
            acc ^= slot.slot_index();
            if let Ok(mut env) = slot.envelope(&setup, 4, Some(4)) {
                let meta_bytes = seed.to_be_bytes();
                let _ = env.write_metadata(&meta_bytes);
                let _ = env.fill_payload_writer(|w| w.put_slice(&seed.to_le_bytes()));
                acc ^= u32::from(env.commit_no_prefix().is_ok());
            }
        }
        if let Some(read) = rx.try_receive() {
            if let Ok(pin) = read.pin() {
                acc ^= u32::from(pin.payload().and_then(|s| s.first()).copied().unwrap_or(0));
            }
        }

        // 2. Direct WireCodec + WireEnvelope framing on SlotWrite/SlotRead
        if let Ok(mut slot) = tx.try_claim() {
            if let Ok(n) = slot.write_framed(&U32BeCodec, &XorTagEnvelope, &seed) {
                acc ^= n as u32;
                let _ = slot.commit(n);
            }
        }
        if let Some(read) = rx.try_receive() {
            let mut decoded = 0u32;
            if read
                .decode_framed(&U32BeCodec, &XorTagEnvelope, &mut decoded)
                .is_ok()
            {
                acc ^= decoded;
            }
            read.release();
        }
        if let Ok(mut slot) = tx.try_claim() {
            if let Ok(n) = slot.write_framed(&U32BeCodec, &NoEnvelope, &seed) {
                let _ = slot.commit(n);
            }
        }
        if let Some(read) = rx.try_receive() {
            let mut decoded = 0u32;
            let _ = read.decode_framed(&U32BeCodec, &NoEnvelope, &mut decoded);
            acc ^= decoded;
        }
    }

    // 3. PinnedForeignOwner<SpscSlotPool> shared try_split + TeardownBarriers
    let owner = Pin::static_ref(&PROBE_OWNER);
    if owner.try_install_default().is_ok() {
        if let Ok(active) = owner.enter() {
            if let Ok((mut tx, mut rx)) = active.try_split() {
                if let Ok(slot) = tx.try_claim() {
                    if let Ok(mut env) = slot.envelope(&PROBE_SETUP, 0, Some(4)) {
                        let _ = env.fill_payload_writer(|w| w.put_slice(&seed.to_le_bytes()));
                        let _ = env.commit_no_prefix();
                    }
                }
                if let Some(read) = rx.try_receive() {
                    acc ^= read.len() as u32;
                }
            }
            drop(active);
        }
        owner.revoke();
        acc ^= u32::from(owner.confirm_and_destroy(TeardownBarriers::ALL).is_ok());
    }

    let mut snap = Snapshot::<16>::new();
    if snap.capture(Some(black_box(b"snap"))).is_ok() {
        acc ^= u32::from(snap.payload().and_then(|s| s.first()).copied().unwrap_or(0));
        snap.clear_scrub();
    }
    let refused: Result<(), CustodyRefused<RefusalCode, u32>> =
        Err(CustodyRefused::from_refusal(PROBE_INVALID, seed));
    acc ^ u32::from(refused.abandon_err().is_err())
}

#[no_mangle]
#[inline(never)]
pub fn audit_zeroize_and_scrub(seed: u32) -> u32 {
    let mut acc = 0u32;
    let mut raw = [seed as u8; 16];
    {
        let mut guard = ZeroizeOnDrop::new(&mut raw);
        if let Some(b) = guard.first_mut() {
            *b ^= 0x5A;
            acc ^= u32::from(*b);
        }
    }
    acc ^= u32::from(raw[0]);

    if let Ok(mut tok) = TokenBuf::<32>::from_bytes(black_box(b"ecu-secret-tok")) {
        {
            let g = ZeroizeOnDrop::new(&mut tok);
            acc ^= g.expose_secret().len() as u32;
        }
        acc ^= u32::from(tok.is_empty());
    }

    let mut seed74 = SafetySeed74::from_be_bytes([seed as u8; 10]);
    {
        let g = ZeroizeOnDrop::new(&mut seed74);
        acc ^= g.low_bits() as u32;
    }
    acc ^= seed74.low_bits() as u32;

    let mut buf = [0xAAu8; 16];
    {
        let mut sr = ScrubRef::new(&mut buf);
        acc ^= u32::from(sr.is_armed());
        sr.disarm();
        sr.rearm();
    }
    acc ^= u32::from(buf[0]);

    let mut owned = Scrubbing::new([seed as u8; 16]);
    owned.scrub_now();
    acc ^= u32::from(owned[0]);

    // Prove 0 B stack copy when volatile-scrubbing 4,592 B `LargeTokenAttributes` and
    // 4,608 B `LargeTokenFrame` in place inside `.bss` within the 4,096 B stack budget.
    if let Ok(large_attrs) = PROBE_LARGE_ATTRS.try_take() {
        {
            let guard = ZeroizeOnDrop::new(&mut *large_attrs);
            acc ^= u32::from(guard.ttl());
        }
        acc ^= u32::from(large_attrs.kind().is_none());
    }
    if let Ok(large_frame) = PROBE_LARGE_FRAME.try_take() {
        {
            let guard = ZeroizeOnDrop::new(&mut *large_frame);
            acc ^= u32::from(guard.wire_format().0);
        }
        acc ^= u32::from(large_frame.payload_len().is_none());
    }
    acc
}

#[no_mangle]
#[inline(never)]
pub fn audit_regions_and_uninit(seed: u32) -> u32 {
    let mut returns = 0;
    let mut acc =
        u32::from(audit_rx(black_box(b"readOnly"), black_box(&mut returns))) ^ black_box(returns);
    if let Ok(dma_desc) = RegionDescriptor::try_dma_aligned(2, 32, ALIGN_32, ALIGN_64) {
        acc ^= u32::from(dma_desc.is_geometry_valid());
        // SAFETY: Probe runs on local coherent memory with no noncoherent DMA engine.
        if let Ok(token) = unsafe { CoherentCacheToken::new_attested(&dma_desc) } {
            acc ^= token.line().bytes();
        }
    }
    if let Ok(setup) = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        ALIGN_8.bytes(),
        32,
    ) {
        if let Ok(layout) = FrameLayout::for_aligned_slot(&setup, seed as usize, Some(4), 32) {
            acc ^= layout.payload_offset() as u32;
        }
    }
    let ro_backing: &'static [u8; 8] = b"readOnly";
    if let Ok(ro_desc) = RegionDescriptor::try_local_aligned(1, 8, PowerOfTwoAlign::ONE) {
        let base = NonNull::from(ro_backing).cast::<u8>();
        // SAFETY: `ro_backing` is an immutable static byte array with valid read provenance.
        if let Ok(mapping) = unsafe { MappedArena::new_attested((), ro_desc, base, 8) } {
            let ptr = base.as_ptr().cast_const();
            // SAFETY: `ptr` equals `base` inside the attested 8-byte immutable static.
            if let Ok(span) = unsafe { mapping.verify_slice(ptr, 4, 0, 0, PowerOfTwoAlign::ONE) } {
                acc ^= u32::from(span.first().copied().unwrap_or(0));
            }
        }
    }
    if let Ok(at_desc) = RegionDescriptor::try_local_aligned(1, 16, PowerOfTwoAlign::ONE) {
        let base = NonNull::from(&PROBE_ATOMIC_BACKING).cast::<UnsafeCell<u8>>();
        // SAFETY: `PROBE_ATOMIC_BACKING` is a static `[AtomicU8; 16]` with valid interior-mutable `!Freeze` provenance.
        if let Ok(arena) = unsafe { AtomicMappedArena::new_attested((), at_desc, base, 16) } {
            let mut dst = [0u8; 4];
            if arena
                .copy_slot_atomic(0, 0, &mut dst, PowerOfTwoAlign::ONE)
                .is_ok()
            {
                acc ^= u32::from(dst[0]);
            }
        }
    }
    if let Ok(once_buf) = PROBE_ONCE.try_take() {
        acc ^= u32::from(once_buf[0]);
    }
    let mut tx_ok = ProbeTx {
        data: [MaybeUninit::uninit(); 8],
        started: false,
        committed: false,
        written: 0,
    };
    let written = tx_ok
        .initialize(|c| {
            c.put_slice(&seed.to_le_bytes())?;
            c.put_u8(0x5A)
        })
        .unwrap_or(0) as u32;
    let mut tx_abort = ProbeTx {
        data: [MaybeUninit::uninit(); 8],
        started: false,
        committed: false,
        written: 0,
    };
    let aborted = tx_abort
        .initialize(|c| {
            let _ = c.put_u8(seed as u8);
            let _ = c.put_zeros(2);
            Err(PROBE_INVALID)
        })
        .is_err();
    let _ = tx_abort.abort();
    acc ^ written ^ u32::from(aborted && tx_ok.committed) ^ (tx_ok.written as u32)
}

#[no_mangle]
#[inline(never)]
pub fn audit_platform_atomics(seed: u32) -> u32 {
    let mut acc = 0u32;
    if let Ok(mut ring) = SpscRing::<2>::try_new() {
        let (mut tx, mut rx) = ring.split();
        if tx.try_push(seed).is_ok() {
            acc ^= rx.try_pop().unwrap_or(0);
        }
    }
    if let Ok(mut channel) = SeqLockCopy::<9>::try_new() {
        let mut private = [0u8; 32];
        let (mut writer, reader) = channel.split();
        if writer.try_publish(&seed.to_le_bytes()).is_ok() {
            acc ^= reader.try_snapshot(&mut private, 2).unwrap_or(0) as u32;
            black_box(private);
        }
    }
    let counter = PortableCounter64::new(u64::from(seed));
    acc ^= counter.try_issue_nonzero().unwrap_or(0) as u32;
    acc ^= counter.try_load().unwrap_or(0) as u32;
    let fence = RevokeFence::new();
    let guard = fence.try_enter();
    fence.revoke();
    drop(guard);
    acc ^= u32::from(fence.take_wake_debt() && fence.is_quiescent());
    let owner = core::pin::pin!(PinnedForeignOwner::new_unregistered(Device(seed)));
    let active = owner.as_ref().try_enter();
    owner.as_ref().revoke();
    drop(active);
    owner.as_ref().mark_foreign_disabled();
    owner.as_ref().mark_callbacks_joined();
    owner.as_ref().mark_samples_returned();
    owner.as_ref().mark_device_completed();
    acc ^ u32::from(owner.as_ref().try_destroy().is_ok())
}

pub fn up_audit_entry() {
    let seed = black_box(2u32);
    black_box(audit_spsc_pool_and_tx_backing(seed));
    black_box(audit_zeroize_and_scrub(seed));
    black_box(audit_regions_and_uninit(seed));
    black_box(audit_platform_atomics(seed));
}
