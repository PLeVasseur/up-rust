// SPDX-License-Identifier: Apache-2.0
//! Bare-metal QEMU smoke suite for clean-room `up-binding-core` (`QEMU_EMULATED_ONLY`).
//!
//! Covers `SpscSlotPool::try_split`, `SlotWrite: TxBacking`, `TxEnvelope`, `SlotRead: RxBacking`,
//! `RxPin`, `WireCodec`/`WireEnvelope` slot framing, `ZeroizeOnDrop`, `ScrubRef`, `Scrubbing`,
//! `SlotWriter`, `RegionDescriptor`, `AtomicMappedArena`, `SpscRing`, `SeqLockCopy`,
//! `PortableCounter64`, `RevokeFence`, `PinnedForeignOwner`, `StaticOnce`, and `TeardownBarriers`.
#![deny(unsafe_op_in_unsafe_fn)]

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::pin::Pin;
use core::ptr::NonNull;
use core::sync::atomic::AtomicU8;

use up_binding_core::platform::{
    Align8, AtomicMappedArena, PinnedForeignOwner, PortableCounter64, RegionDescriptor,
    RevokeFence, SeqLockCopy, SlotWriter, SpscRing, SpscSlotPool, StaticOnce, TeardownBarriers,
    ALIGN_32, ALIGN_64,
};
use up_binding_core::{
    CustodyRefused, FrameLayout, ResultCustodyExt, ScrubRef, Scrubbing, Snapshot, WriterTrust,
    ZeroizeOnDrop,
};
use up_core::attributes::TokenBuf;
use up_core::platform::PowerOfTwoAlign;
use up_core::uuid::SafetySeed74;
use up_core::wire::{NoEnvelope, WireCodec, WireEnvelope};
use up_core::{route_setup, RefusalCode, RouteSetup, UCode, UStatusCode, WireFormatId};

static SMOKE_POOL: SpscSlotPool<2, 64, Align8> = SpscSlotPool::new();
static SMOKE_OWNER: PinnedForeignOwner<SpscSlotPool<2, 64, Align8>> =
    PinnedForeignOwner::new_uninitialized();
static SMOKE_ONCE: StaticOnce<[u8; 16]> = StaticOnce::new([0u8; 16]);
static SMOKE_ATOMIC_MEM: [AtomicU8; 8] = [
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
    AtomicU8::new(0),
];

const SMOKE_INVALID: RefusalCode = RefusalCode::from_code(UCode::InvalidArgument).unwrap();
const SMOKE_SETUP: RouteSetup = route_setup!(DirectTrustedSealed, Bidirectional, 8, 32);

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

#[repr(C, align(4))]
struct SmokeTx {
    data: [MaybeUninit<u8>; 8],
    started: bool,
    committed: bool,
    written: usize,
}

impl SmokeTx {
    fn new_sentinel() -> Self {
        Self {
            data: [MaybeUninit::new(0xEE); 8],
            started: false,
            committed: false,
            written: 0,
        }
    }

    fn inspect(&self) -> [u8; 8] {
        let mut out = [0u8; 8];
        for (dst, cell) in out.iter_mut().zip(&self.data) {
            // SAFETY: `SmokeTx` initializes every cell with sentinel `0xEE` and writes only initialized bytes.
            *dst = unsafe { cell.assume_init() };
        }
        out
    }

    fn initialize(
        &mut self,
        fill: impl FnOnce(&mut SlotWriter<'_>) -> Result<(), RefusalCode>,
    ) -> Result<usize, RefusalCode> {
        if self.started {
            return Err(SMOKE_INVALID);
        }
        self.started = true;
        self.written = SlotWriter::initialize_slice(&mut self.data, fill)?;
        self.committed = true;
        Ok(self.written)
    }

    fn abort(&mut self) -> Result<(), RefusalCode> {
        if self.committed {
            return Err(SMOKE_INVALID);
        }
        self.started = true;
        self.data.fill(MaybeUninit::new(0));
        Ok(())
    }
}

#[inline(never)]
fn smoke_spsc_pool(check: &mut dyn FnMut(&'static str, bool)) {
    let split_ok = match SMOKE_POOL.try_split() {
        Ok((mut tx, mut rx)) => {
            let second_refused = SMOKE_POOL.try_split().is_err();

            // SlotWrite: TxBacking -> TxEnvelope -> commit_no_prefix -> SlotRead::pin
            let env_ok = match tx.try_claim() {
                Ok(slot) => {
                    let base = slot.base_addr();
                    match slot.envelope(&SMOKE_SETUP, 4, Some(4)) {
                        Ok(mut env) => {
                            let m_ok = env.write_metadata(b"META").is_ok();
                            let p_ok = env.fill_payload_writer(|w| w.put_slice(b"BODY")) == Ok(4);
                            let c_ok = env.commit_no_prefix().is_ok();
                            let rx_ok = match rx.try_receive() {
                                Some(read) => match read.pin() {
                                    Ok(pin) => {
                                        let bytes_ok =
                                            pin.payload() == Some(&b"META\0\0\0\0BODY"[..]);
                                        let ptr_ok = pin
                                            .payload()
                                            .is_some_and(|p| p.as_ptr().addr() == base);
                                        drop(pin);
                                        bytes_ok && ptr_ok
                                    }
                                    Err(_) => false,
                                },
                                None => false,
                            };
                            m_ok && p_ok && c_ok && rx_ok
                        }
                        Err(_) => false,
                    }
                }
                Err(_) => false,
            };
            check(
                "spsc try_split + TxBacking envelope + RxPin",
                env_ok && second_refused,
            );

            // Direct WireCodec + WireEnvelope framing and NoEnvelope round-trip
            let framed_ok = match tx.try_claim() {
                Ok(mut slot) => {
                    let n = slot.write_framed(&U32BeCodec, &XorTagEnvelope, &0xCAFE_BABE);
                    let pushed = n == Ok(6) && slot.commit(6).is_ok();
                    let decoded_ok = match rx.try_receive() {
                        Some(read) => {
                            let mut val = 0u32;
                            let ok = read
                                .decode_framed(&U32BeCodec, &XorTagEnvelope, &mut val)
                                .is_ok()
                                && val == 0xCAFE_BABE;
                            read.release();
                            ok
                        }
                        None => false,
                    };
                    pushed && decoded_ok
                }
                Err(_) => false,
            };
            check("spsc SlotWrite::write_framed + decode_framed", framed_ok);

            let raw_ok = {
                let pushed_idx = match tx.try_claim() {
                    Ok(mut slot) => {
                        let idx = slot.slot_index();
                        let n = slot.write_framed(&U32BeCodec, &NoEnvelope, &0x1234_5678);
                        if n == Ok(4) && slot.commit(4).is_ok() {
                            Some(idx)
                        } else {
                            None
                        }
                    }
                    Err(_) => None,
                };
                let decoded_ok = pushed_idx.is_some()
                    && match rx.try_receive() {
                        Some(read) => {
                            let mut val = 0u32;
                            let ok = read
                                .decode_framed(&U32BeCodec, &NoEnvelope, &mut val)
                                .is_ok()
                                && val == 0x1234_5678;
                            drop(read);
                            ok
                        }
                        None => false,
                    };
                let drop_wiped = match pushed_idx {
                    Some(dropped_idx) if decoded_ok => {
                        let first_outcome = match tx.try_claim() {
                            Ok(mut first) => {
                                if first.slot_index() == dropped_idx {
                                    let wiped = first.as_mut_slice().iter().all(|&b| b == 0);
                                    first.abort();
                                    Ok(wiped)
                                } else if first.commit(0).is_ok() {
                                    Err(true)
                                } else {
                                    Err(false)
                                }
                            }
                            Err(_) => Err(false),
                        };
                        match first_outcome {
                            Ok(wiped) => wiped,
                            Err(true) => {
                                let second_ok = match tx.try_claim() {
                                    Ok(mut second) => {
                                        let ok = second.slot_index() == dropped_idx
                                            && second.as_mut_slice().iter().all(|&b| b == 0);
                                        second.abort();
                                        ok
                                    }
                                    Err(_) => false,
                                };
                                let drained = rx.try_receive().is_some_and(|r| r.is_empty());
                                second_ok && drained
                            }
                            Err(false) => false,
                        }
                    }
                    _ => false,
                };
                decoded_ok && drop_wiped
            };
            check("spsc NoEnvelope round-trip + drop wipe", raw_ok);

            // Exhaustion + abort wipes and recycles slot
            let exhaust_ok = {
                let p1 = tx
                    .try_claim()
                    .is_ok_and(|s| s.write_and_commit(b"one").is_ok());
                let p2 = tx
                    .try_claim()
                    .is_ok_and(|s| s.write_and_commit(b"two").is_ok());
                let full = tx.try_claim().is_err();
                let r1 = rx.try_receive().is_some_and(|r| r.as_bytes() == b"one");
                let r2 = rx.try_receive().is_some_and(|r| r.as_bytes() == b"two");
                let mut wrote_and_aborted = false;
                if let Ok(mut s) = tx.try_claim() {
                    let _ = s.write_bytes(b"SECRET!!");
                    s.abort();
                    wrote_and_aborted = true;
                }
                let abort_wiped = wrote_and_aborted
                    && match tx.try_claim() {
                        Ok(mut clean) => {
                            let wiped = clean.as_mut_slice().iter().all(|&b| b == 0);
                            clean.abort();
                            wiped
                        }
                        Err(_) => false,
                    };
                p1 && p2 && full && r1 && r2 && abort_wiped
            };
            check("spsc exhaustion and abort volatile wipe", exhaust_ok);

            drop((tx, rx));
            true
        }
        Err(_) => false,
    };
    // Re-splitting succeeds after both endpoints drop.
    let resplit_ok = split_ok && SMOKE_POOL.try_split().is_ok();
    check("spsc resplit after endpoint drop", resplit_ok);

    // PinnedForeignOwner<SpscSlotPool> shared try_split + TeardownBarriers::ALL
    let owner = Pin::static_ref(&SMOKE_OWNER);
    let pinned_ok = owner.try_install_default().is_ok()
        && match owner.enter() {
            Ok(active) => {
                let ok = match active.try_split() {
                    Ok((mut tx, mut rx)) => {
                        let sent = tx
                            .try_claim()
                            .is_ok_and(|s| s.write_and_commit(b"hi").is_ok());
                        let got = rx.try_receive().is_some_and(|r| r.as_bytes() == b"hi");
                        drop((tx, rx));
                        sent && got
                    }
                    Err(_) => false,
                };
                drop(active);
                owner.revoke();
                ok && owner.confirm_and_destroy(TeardownBarriers::ALL).is_ok()
                    && owner.is_destroyed()
            }
            Err(_) => false,
        };
    check(
        "pinned foreign owner spsc try_split and teardown",
        pinned_ok,
    );
}

#[inline(never)]
fn smoke_zeroize_and_scrub(check: &mut dyn FnMut(&'static str, bool)) {
    fn early_return(
        token: &mut TokenBuf<16>,
        seed: &mut SafetySeed74,
        raw: &mut [u8; 8],
    ) -> Result<(), UCode> {
        let _tg = ZeroizeOnDrop::new(token);
        let _sg = ZeroizeOnDrop::new(seed);
        let _rg = ZeroizeOnDrop::new(raw);
        Err(UCode::PermissionDenied)
    }

    let mut token = match TokenBuf::<16>::from_bytes(b"0123456789abcdef") {
        Ok(t) => t,
        Err(_) => {
            check("zeroize_on_drop early return", false);
            return;
        }
    };
    let mut seed = SafetySeed74::from_be_bytes([0xFF; 10]);
    let mut raw = *b"secrets!";
    let err = early_return(&mut token, &mut seed, &mut raw);
    check(
        "zeroize_on_drop wipes on early return",
        err == Err(UCode::PermissionDenied)
            && token.is_empty()
            && seed.to_be_bytes() == [0u8; 10]
            && raw == [0u8; 8],
    );

    let mut armed = *b"wipe-me!";
    {
        let _g = ScrubRef::new(&mut armed);
    }
    let mut disarmed = *b"keep-me!";
    {
        let mut g = ScrubRef::new(&mut disarmed);
        g.disarm();
    }
    let mut owned = Scrubbing::new(*b"owned123");
    owned.scrub_now();
    check(
        "scrub_ref armed/disarmed and scrubbing",
        armed == [0u8; 8] && &disarmed == b"keep-me!" && *owned == [0u8; 8],
    );
}

#[inline(never)]
fn smoke_uninit(check: &mut dyn FnMut(&'static str, bool)) {
    let mut tx_ok = SmokeTx::new_sentinel();
    let res = tx_ok.initialize(|c| {
        c.put_slice(b"hi")?;
        c.put_zeros(2)?;
        c.put_u8(9)
    });
    check(
        "uninit commit",
        res == Ok(5)
            && tx_ok.committed
            && tx_ok.written == 5
            && tx_ok.inspect() == [b'h', b'i', 0, 0, 9, 0, 0, 0]
            && tx_ok.initialize(|_| Ok(())).is_err(),
    );

    let mut tx_abort = SmokeTx::new_sentinel();
    let aborted = tx_abort.initialize(|c| {
        let _ = c.put_slice(b"AB");
        Err(SMOKE_INVALID)
    });
    check(
        "uninit abort wipe",
        aborted.is_err()
            && !tx_abort.committed
            && tx_abort.inspect() == [0, 0, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE]
            && tx_abort.abort().is_ok()
            && tx_abort.inspect() == [0; 8],
    );
}

pub fn up_smoke(check: &mut dyn FnMut(&'static str, bool)) {
    check(
        "writer trust and frame layout",
        WriterTrust::Unrestricted.admission_path().is_err()
            && WriterTrust::TrustedSealed.admission_path().is_ok()
            && FrameLayout::for_aligned_slot(&SMOKE_SETUP, 9, Some(16), 32)
                .is_ok_and(|l| l.payload_offset() == 16),
    );
    let mut snap = Snapshot::<16>::new();
    check(
        "snapshot capture and wipe",
        snap.capture(Some(b"snap")).is_ok()
            && snap.payload() == Some(&b"snap"[..])
            && snap.capture(None).is_ok()
            && snap.payload().is_none(),
    );
    let refused: Result<(), CustodyRefused<RefusalCode, u32>> =
        Err(CustodyRefused::from_refusal(SMOKE_INVALID, 99));
    check(
        "custody refused abandon_err",
        refused.abandon_err() == Err(SMOKE_INVALID),
    );

    let dma = RegionDescriptor::try_dma_aligned(2, 40, ALIGN_32, ALIGN_64);
    check(
        "region dma descriptor",
        dma.is_ok_and(|d| d.is_geometry_valid() && d.stride == 64 && d.line() == Some(ALIGN_64))
            && RegionDescriptor::try_local_aligned(0, 40, ALIGN_32).is_err(),
    );

    let atomic_arena_ok = RegionDescriptor::try_local_aligned(1, 8, PowerOfTwoAlign::ONE)
        .is_ok_and(|desc| {
            let base = NonNull::from(&SMOKE_ATOMIC_MEM).cast::<UnsafeCell<u8>>();
            // SAFETY: `SMOKE_ATOMIC_MEM` is a static `[AtomicU8; 8]` with interior-mutable `!Freeze` provenance.
            unsafe { AtomicMappedArena::new_attested((), desc, base, 8) }.is_ok_and(|arena| {
                let mut out = [0xFFu8; 4];
                arena
                    .copy_slot_atomic(0, 0, &mut out, PowerOfTwoAlign::ONE)
                    .is_ok()
                    && out == [0u8; 4]
            })
        });
    check("atomic mapped arena copy_slot_atomic", atomic_arena_ok);

    check(
        "static once take and refuse second",
        SMOKE_ONCE.try_take().is_ok() && SMOKE_ONCE.try_take().is_err(),
    );

    smoke_spsc_pool(check);
    smoke_zeroize_and_scrub(check);
    smoke_uninit(check);

    if let Ok(mut ring) = SpscRing::<2>::try_new() {
        let (mut tx, mut rx) = ring.split();
        check(
            "spsc ring fifo",
            tx.try_push(7).is_ok()
                && tx.try_push(8).is_ok()
                && tx.try_push(9).err().map(|r| r.into_inner()) == Some(9)
                && rx.try_pop() == Some(7)
                && rx.try_pop() == Some(8)
                && rx.try_pop().is_none(),
        );
    } else {
        check("spsc ring fifo", false);
    }

    if let Ok(mut seq) = SeqLockCopy::<3>::try_new() {
        let (mut writer, reader) = seq.split();
        let mut scratch = [0xff; 8];
        check(
            "seqlock empty wipe",
            reader.try_snapshot(&mut scratch, 1).is_err() && scratch == [0; 8],
        );
        check(
            "seqlock snapshot",
            writer.try_publish(b"abcde").is_ok()
                && reader.try_snapshot(&mut scratch, 1) == Ok(5)
                && scratch == *b"abcde\0\0\0",
        );
    } else {
        check("seqlock snapshot", false);
    }

    let counter = PortableCounter64::new(u64::MAX);
    check(
        "counter saturation",
        counter.try_issue_nonzero() == Ok(u64::MAX)
            && counter.try_issue_nonzero().err().map(|e| e.code())
                == Some(UCode::ResourceExhausted),
    );

    let fence = RevokeFence::new();
    let guard = fence.try_enter();
    fence.revoke();
    check(
        "revoke fence active",
        guard.is_ok() && !fence.is_quiescent() && fence.try_enter().is_err(),
    );
    drop(guard);
    check(
        "revoke fence quiescent",
        fence.is_quiescent() && fence.take_wake_debt() && !fence.take_wake_debt(),
    );
}
