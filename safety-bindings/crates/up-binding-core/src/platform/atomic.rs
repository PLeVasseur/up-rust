// SPDX-License-Identifier: Apache-2.0
#![forbid(unsafe_code)]

//! Bounded operations with 32-bit atomic words. Without CAS the constructors or operations refuse.
#[cfg(not(target_has_atomic = "32"))]
use crate::platform::REFUSAL_UNIMPLEMENTED;
#[cfg(target_has_atomic = "32")]
use crate::platform::{
    REFUSAL_ABORTED, REFUSAL_DATA_LOSS, REFUSAL_FAILED_PRECONDITION, REFUSAL_INVALID_ARGUMENT,
    REFUSAL_OUT_OF_RANGE, REFUSAL_RESOURCE_EXHAUSTED,
};
use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;
#[cfg(target_has_atomic = "32")]
use core::sync::atomic::{AtomicU32, Ordering};
use up_core::RefusalCode;

#[cfg(target_has_atomic = "32")]
const MAX_VALID_EVEN_VERSION: u32 = 0xFFFF_FFFC;

/// Wait-free bounded single-producer / single-consumer ring of `u32` ledger keys
/// (NEVER raw pointers!). Power-of-two `0 < N < 2^31`; wrapping `u32` `head`/`tail`
/// with occupancy `tail.wrapping_sub(head) <= N` and index mask `N - 1`.
///
/// Ordering:
/// * `try_push`: load `head` (`Acquire`), check `tail.wrapping_sub(head) < N`, store cell
///   (`Relaxed`), store `tail.wrapping_add(1)` (`Release`).
/// * `try_pop`: load `tail` (`Acquire`), check `head != tail`, load cell (`Relaxed`),
///   store `head.wrapping_add(1)` (`Release`).
#[must_use]
pub struct SpscRing<const N: usize> {
    #[cfg(target_has_atomic = "32")]
    head: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    tail: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    cells: [AtomicU32; N],
}

/// Unique non-`Clone` producer endpoint borrowing [`SpscRing`].
#[must_use]
pub struct Producer<'a, const N: usize> {
    ring: &'a SpscRing<N>,
}

/// Unique non-`Clone` consumer endpoint borrowing [`SpscRing`].
#[must_use]
pub struct Consumer<'a, const N: usize> {
    ring: &'a SpscRing<N>,
}

impl<const N: usize> SpscRing<N> {
    /// Construct a ring iff `N > 0`, `N.is_power_of_two()`, `N < (1usize << 31)`, and 32-bit atomics exist.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` on bad `N`; `Unimplemented` without `target_has_atomic = "32"`).
    pub fn try_new() -> Result<Self, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if !N.is_power_of_two() || N >= 1usize << 31 {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            Ok(Self {
                head: AtomicU32::new(0),
                tail: AtomicU32::new(0),
                cells: [const { AtomicU32::new(0) }; N],
            })
        }
    }

    /// Split `&mut self` into unique non-`Clone` producer and consumer handles (zero `unsafe`).
    pub fn split(&mut self) -> (Producer<'_, N>, Consumer<'_, N>) {
        (Producer { ring: self }, Consumer { ring: self })
    }
}

impl<const N: usize> Producer<'_, N> {
    /// Push a ledger key.
    ///
    /// # Errors
    /// Returns the original key if full, preserving unread cells.
    pub fn try_push(&mut self, key: u32) -> Result<(), u32> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = self.ring;
            Err(key)
        }
        #[cfg(target_has_atomic = "32")]
        {
            let tail = self.ring.tail.load(Ordering::Relaxed);
            let head = self.ring.head.load(Ordering::Acquire);
            if tail.wrapping_sub(head) as usize >= N {
                return Err(key);
            }
            let cell = self
                .ring
                .cells
                .get(tail as usize & N.wrapping_sub(1))
                .ok_or(key)?;
            cell.store(key, Ordering::Relaxed);
            self.ring
                .tail
                .store(tail.wrapping_add(1), Ordering::Release);
            Ok(())
        }
    }
}

impl<const N: usize> Consumer<'_, N> {
    /// Pop oldest `key`, or `None` if empty.
    #[must_use]
    pub fn try_pop(&mut self) -> Option<u32> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = self.ring;
            None
        }
        #[cfg(target_has_atomic = "32")]
        {
            let head = self.ring.head.load(Ordering::Relaxed);
            if head == self.ring.tail.load(Ordering::Acquire) {
                return None;
            }
            let cell = self.ring.cells.get(head as usize & N.wrapping_sub(1))?;
            let key = cell.load(Ordering::Relaxed);
            self.ring
                .head
                .store(head.wrapping_add(1), Ordering::Release);
            Some(key)
        }
    }
}

/// Atomic-only seqlock snapshot channel (`WORDS >= 1`; word 0 = byte length, words `1..WORDS` =
/// zero-padded LE 32-bit payload chunks; max payload `min(4 * (WORDS - 1), u32::MAX)`).
///
/// Every concurrent word (`epoch`, `version`, `length`, and payload words at offsets `0/4/8/12`)
/// is an aligned `AtomicU32` accessed with `Ordering::SeqCst` — **zero non-atomic data-race UB**.
///
/// * `(0, 0)` = empty/unpublished (`try_snapshot` rejects `0 -> 0` with `FailedPrecondition`).
/// * Odd `version` = writer active (or dead/interrupted writer quarantining the channel).
/// * Even `version` in `2..=0xFFFF_FFFC` = published; `0xFFFF_FFFE` is never emitted.
/// * At `version == 0xFFFF_FFFC` (`epoch < u32::MAX`), publishing claims `0xFFFF_FFFD`, advances
///   `epoch` by 1, writes length and payload, and publishes `version = 2`.
/// * Terminal `(u32::MAX, 0xFFFF_FFFC)` is rejected before modification with `ResourceExhausted`.
/// * Publication is exclusive to [`SeqLockWriter::try_publish`] obtained from [`Self::split`].
#[must_use]
#[repr(C)]
pub struct SeqLockCopy<const WORDS: usize> {
    #[cfg(target_has_atomic = "32")]
    epoch: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    version: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    words: [AtomicU32; WORDS],
}

/// Exclusive single-writer handle borrowing [`SeqLockCopy`].
///
/// `Send + !Sync + !Clone + !Copy`: enforces single-writer exclusivity statically at compile time.
#[must_use]
pub struct SeqLockWriter<'a, const WORDS: usize> {
    channel: &'a SeqLockCopy<WORDS>,
    _not_sync: PhantomData<Cell<()>>,
}

/// Shareable reader handle borrowing [`SeqLockCopy`].
#[must_use]
#[derive(Copy, Clone)]
pub struct SeqLockReader<'a, const WORDS: usize> {
    channel: &'a SeqLockCopy<WORDS>,
}

impl<const WORDS: usize> SeqLockCopy<WORDS> {
    /// Construct iff `WORDS >= 1`, `4 * (WORDS - 1)` fits `usize`/`u32`, and 32-bit atomics exist.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` or `Unimplemented`).
    pub fn try_new() -> Result<Self, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            if WORDS == 0 || WORDS > (u32::MAX as usize / 4).wrapping_add(1) {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            Ok(Self {
                epoch: AtomicU32::new(0),
                version: AtomicU32::new(0),
                words: [const { AtomicU32::new(0) }; WORDS],
            })
        }
    }

    /// Split `&mut self` into an exclusive non-`Clone`, `!Sync` writer handle and a shareable
    /// reader handle.
    pub fn split(&mut self) -> (SeqLockWriter<'_, WORDS>, SeqLockReader<'_, WORDS>) {
        (
            SeqLockWriter {
                channel: self,
                _not_sync: PhantomData,
            },
            SeqLockReader { channel: self },
        )
    }

    /// Copy one coherent snapshot into disjoint `private` scratch within `attempts` budget.
    /// Wipes `private` on every refusal.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `attempts == 0`, `FailedPrecondition` if empty,
    /// `Aborted` if retries exhausted or writer active/corrupt, `DataLoss` if stable length
    /// exceeds channel capacity, `OutOfRange` if `private` is shorter than stable published length,
    /// `Unimplemented` without 32-bit atomics).
    pub fn try_snapshot(&self, private: &mut [u8], attempts: u32) -> Result<usize, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        let result = {
            let _ = attempts;
            Err(REFUSAL_UNIMPLEMENTED)
        };
        #[cfg(target_has_atomic = "32")]
        let result = self.read_snapshot(private, attempts);
        if result.is_err() {
            crate::uninit::volatile_zero(private);
        }
        result
    }

    #[cfg(target_has_atomic = "32")]
    fn read_snapshot(&self, private: &mut [u8], attempts: u32) -> Result<usize, RefusalCode> {
        if attempts == 0 {
            return Err(REFUSAL_INVALID_ARGUMENT);
        }
        let (length, payload) = self.words.split_first().ok_or(REFUSAL_INVALID_ARGUMENT)?;
        let max_bytes = core::mem::size_of_val(payload);
        let mut refusal = REFUSAL_FAILED_PRECONDITION;
        for _ in 0..attempts {
            let e1 = self.epoch.load(Ordering::SeqCst);
            let v1 = self.version.load(Ordering::SeqCst);
            if e1 == 0 && v1 == 0 {
                continue;
            }
            refusal = REFUSAL_ABORTED;
            if (v1 & 1) != 0 || v1 == 0 || v1 > MAX_VALID_EVEN_VERSION {
                continue;
            }
            let len = length.load(Ordering::SeqCst) as usize;
            if len <= max_bytes && len <= private.len() {
                let mut out = private.iter_mut();
                for word in payload {
                    for byte in word.load(Ordering::SeqCst).to_le_bytes() {
                        if let Some(dest) = out.next() {
                            *dest = byte;
                        }
                    }
                }
            }
            let v2 = self.version.load(Ordering::SeqCst);
            let e2 = self.epoch.load(Ordering::SeqCst);
            if v1 != v2 || e1 != e2 {
                continue;
            }
            if len > max_bytes {
                return Err(REFUSAL_DATA_LOSS);
            }
            let Some(tail) = private.get_mut(len..) else {
                return Err(REFUSAL_OUT_OF_RANGE);
            };
            crate::uninit::volatile_zero(tail);
            return Ok(len);
        }
        Err(refusal)
    }
}

impl<const WORDS: usize> SeqLockWriter<'_, WORDS> {
    /// Publish `image` atomically via CAS `even -> odd`, word writes, and final even publication.
    ///
    /// At `version == 0xFFFF_FFFC` (`epoch < u32::MAX`), publishes `0xFFFF_FFFD`, advances `epoch`
    /// once, updates length and payload, then publishes `version = 2`. Never emits `0xFFFF_FFFE`.
    ///
    /// # Errors
    /// [`RefusalCode`] (`InvalidArgument` if `image` exceeds capacity, `Aborted` if odd version
    /// is observed or CAS fails, `DataLoss` if an impossible stamp is observed,
    /// `ResourceExhausted` at terminal `(u32::MAX, 0xFFFF_FFFC)`, `Unimplemented` without 32-bit
    /// atomics).
    pub fn try_publish(&mut self, image: &[u8]) -> Result<(), RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = (self.channel, image);
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            let (length, payload) = self
                .channel
                .words
                .split_first()
                .ok_or(REFUSAL_INVALID_ARGUMENT)?;
            if image.len() > core::mem::size_of_val(payload) {
                return Err(REFUSAL_INVALID_ARGUMENT);
            }
            let epoch = self.channel.epoch.load(Ordering::SeqCst);
            let version = self.channel.version.load(Ordering::SeqCst);
            if version & 1 != 0 {
                return Err(REFUSAL_ABORTED);
            }
            if version > MAX_VALID_EVEN_VERSION || (epoch > 0 && version == 0) {
                return Err(REFUSAL_DATA_LOSS);
            }
            if epoch == u32::MAX && version == MAX_VALID_EVEN_VERSION {
                return Err(REFUSAL_RESOURCE_EXHAUSTED);
            }
            self.channel
                .version
                .compare_exchange(
                    version,
                    version.wrapping_add(1),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .map_err(|_| REFUSAL_ABORTED)?;
            let next_version = if version == MAX_VALID_EVEN_VERSION {
                self.channel
                    .epoch
                    .store(epoch.wrapping_add(1), Ordering::SeqCst);
                2
            } else {
                version.wrapping_add(2)
            };
            length.store(image.len() as u32, Ordering::SeqCst);
            let mut input = image.iter().copied();
            for word in payload {
                let bytes = [
                    input.next().unwrap_or(0),
                    input.next().unwrap_or(0),
                    input.next().unwrap_or(0),
                    input.next().unwrap_or(0),
                ];
                word.store(u32::from_le_bytes(bytes), Ordering::SeqCst);
            }
            self.channel.version.store(next_version, Ordering::SeqCst);
            Ok(())
        }
    }
}

impl<const WORDS: usize> SeqLockReader<'_, WORDS> {
    /// Copy one coherent snapshot into disjoint `private` scratch within `attempts` budget.
    ///
    /// # Errors
    /// As for [`SeqLockCopy::try_snapshot`].
    pub fn try_snapshot(&self, private: &mut [u8], attempts: u32) -> Result<usize, RefusalCode> {
        self.channel.try_snapshot(private, attempts)
    }
}

/// Monotonic 64-bit counter built entirely from 32-bit atomic words.
///
/// `gate`: `0` = unlocked, `1` = busy (locked by active single-attempt CAS), `2` = permanently exhausted.
/// * Single bounded `Acquire` CAS (`0 -> 1`): refuses busy (`Aborted`) without spinning or torn reads!
/// * Issues `u64::MAX` once, then transitions `gate` to sticky `2` (`Release`), refusing all subsequent
///   `try_issue_nonzero` calls with `ResourceExhausted` (never wraps!).
#[must_use]
pub struct PortableCounter64 {
    #[cfg(target_has_atomic = "32")]
    gate: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    low: AtomicU32,
    #[cfg(target_has_atomic = "32")]
    high: AtomicU32,
}

impl PortableCounter64 {
    /// Construct starting at `next` (`0` skips straight to `1` on first `try_issue_nonzero`).
    pub const fn new(next: u64) -> Self {
        #[cfg(not(target_has_atomic = "32"))]
        let _ = next;
        Self {
            #[cfg(target_has_atomic = "32")]
            gate: AtomicU32::new(0),
            #[cfg(target_has_atomic = "32")]
            low: AtomicU32::new(next as u32),
            #[cfg(target_has_atomic = "32")]
            high: AtomicU32::new((next >> 32) as u32),
        }
    }

    /// Snapshot current value with a single non-spinning `Acquire` CAS; refuses busy (`Aborted`).
    ///
    /// # Errors
    /// [`RefusalCode`] (`Aborted` on contention, `Unimplemented` without 32-bit atomics).
    pub fn try_load(&self) -> Result<u64, RefusalCode> {
        self.access(false)
    }

    /// Issue the next strictly positive non-wrapping `u64`; issues `u64::MAX` once then latches exhausted.
    ///
    /// # Errors
    /// [`RefusalCode`] (`Aborted` on contention, `ResourceExhausted` once exhausted, `Unimplemented` without 32-bit atomics).
    pub fn try_issue_nonzero(&self) -> Result<u64, RefusalCode> {
        self.access(true)
    }

    fn access(&self, issue: bool) -> Result<u64, RefusalCode> {
        #[cfg(not(target_has_atomic = "32"))]
        {
            let _ = issue;
            Err(REFUSAL_UNIMPLEMENTED)
        }
        #[cfg(target_has_atomic = "32")]
        {
            match self
                .gate
                .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
            {
                Ok(_) => (),
                Err(2) if !issue => return Ok(u64::MAX),
                Err(2) => return Err(REFUSAL_RESOURCE_EXHAUSTED),
                Err(_) => return Err(REFUSAL_ABORTED),
            }
            let value = u64::from(self.high.load(Ordering::Relaxed)) << 32
                | u64::from(self.low.load(Ordering::Relaxed));
            if !issue {
                self.gate.store(0, Ordering::Release);
                return Ok(value);
            }
            let next = value.max(1);
            if let Some(successor) = next.checked_add(1) {
                self.low.store(successor as u32, Ordering::Relaxed);
                self.high.store((successor >> 32) as u32, Ordering::Relaxed);
                self.gate.store(0, Ordering::Release);
            } else {
                self.gate.store(2, Ordering::Release);
            }
            Ok(next)
        }
    }
}

impl<const N: usize> fmt::Debug for Producer<'_, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Producer")
            .field("capacity", &N)
            .finish_non_exhaustive()
    }
}

impl<const N: usize> fmt::Debug for Consumer<'_, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Consumer")
            .field("capacity", &N)
            .finish_non_exhaustive()
    }
}

impl<const N: usize> fmt::Debug for SpscRing<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpscRing")
            .field("capacity", &N)
            .finish_non_exhaustive()
    }
}

impl<const WORDS: usize> fmt::Debug for SeqLockCopy<WORDS> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeqLockCopy")
            .field("capacity", &WORDS)
            .finish_non_exhaustive()
    }
}

impl<const WORDS: usize> fmt::Debug for SeqLockWriter<'_, WORDS> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeqLockWriter")
            .field("capacity", &WORDS)
            .finish_non_exhaustive()
    }
}

impl<const WORDS: usize> fmt::Debug for SeqLockReader<'_, WORDS> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeqLockReader")
            .field("capacity", &WORDS)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for PortableCounter64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PortableCounter64").finish_non_exhaustive()
    }
}

#[cfg(all(target_has_atomic = "32", any(test, kani)))]
mod checks {
    use super::*;

    fn wrap(start: u32, first: u32, second: u32) -> Result<(), RefusalCode> {
        let mut ring = SpscRing::<2>::try_new()?;
        ring.head.store(start, Ordering::Relaxed);
        ring.tail.store(start, Ordering::Relaxed);
        let (mut tx, mut rx) = ring.split();
        assert_eq!(rx.try_pop(), None);
        assert_eq!(tx.try_push(first), Ok(()));
        assert_eq!(tx.try_push(second), Ok(()));
        assert_eq!(tx.try_push(0), Err(0));
        assert_eq!(rx.try_pop(), Some(first));
        assert_eq!(tx.try_push(0), Ok(()));
        assert_eq!(rx.try_pop(), Some(second));
        assert_eq!(rx.try_pop(), Some(0));
        assert_eq!(rx.try_pop(), None);
        assert_eq!(ring.tail.load(Ordering::Relaxed), start.wrapping_add(3));
        assert_eq!(ring.head.load(Ordering::Relaxed), start.wrapping_add(3));
        Ok(())
    }

    #[test]
    fn ring_wrap_and_full_preserve_order() -> Result<(), RefusalCode> {
        wrap(u32::MAX, 77, 12)?;
        wrap(u32::MAX - 1, 0, u32::MAX)
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(5)]
    fn kani_spsc_wrap_and_capacity() {
        assert!(wrap(kani::any(), kani::any(), kani::any()).is_ok());
    }

    fn epoch_wrap_and_terminal(image: [u8; 4]) -> Result<(), RefusalCode> {
        // 1. Epoch wrap: (0, 0xFFFF_FFFC) -> (1, 2) without emitting 0xFFFF_FFFE.
        let mut seq = SeqLockCopy::<2>::try_new()?;
        seq.version.store(MAX_VALID_EVEN_VERSION, Ordering::SeqCst);
        {
            let (mut writer, reader) = seq.split();
            writer.try_publish(&image)?;
            let mut buf = [0u8; 4];
            assert_eq!(reader.try_snapshot(&mut buf, 1)?, 4);
            assert_eq!(buf, image);
        }
        assert_eq!(seq.epoch.load(Ordering::SeqCst), 1);
        assert_eq!(seq.version.load(Ordering::SeqCst), 2);
        assert_eq!(
            seq.words.last().map(|w| w.load(Ordering::SeqCst)),
            Some(u32::from_le_bytes(image))
        );

        // 2. Terminal exhaustion at (u32::MAX, 0xFFFF_FFFC).
        seq.epoch.store(u32::MAX, Ordering::SeqCst);
        seq.version
            .store(MAX_VALID_EVEN_VERSION.wrapping_sub(2), Ordering::SeqCst);
        {
            let (mut writer, reader) = seq.split();
            writer.try_publish(&image)?;
            assert_eq!(writer.try_publish(&[]), Err(REFUSAL_RESOURCE_EXHAUSTED));
            let mut buf = [0u8; 4];
            assert_eq!(reader.try_snapshot(&mut buf, 1)?, 4);
            assert_eq!(buf, image);
        }
        assert_eq!(seq.epoch.load(Ordering::SeqCst), u32::MAX);
        assert_eq!(seq.version.load(Ordering::SeqCst), MAX_VALID_EVEN_VERSION);

        // 3. Odd version quarantines writer and refuses reader with full wipe.
        seq.version.store(3, Ordering::SeqCst);
        {
            let (mut writer, reader) = seq.split();
            assert_eq!(writer.try_publish(&[]), Err(REFUSAL_ABORTED));
            let mut buf = [0x5au8; 4];
            assert_eq!(reader.try_snapshot(&mut buf, 2), Err(REFUSAL_ABORTED));
            assert_eq!(buf, [0u8; 4]);
        }

        // 4. Impossible even stamps (`0xFFFF_FFFE`, or nonzero `epoch` with `version == 0`) are rejected before modification.
        seq.version.store(0xFFFF_FFFE, Ordering::SeqCst);
        {
            let (mut writer, reader) = seq.split();
            assert_eq!(writer.try_publish(&[]), Err(REFUSAL_DATA_LOSS));
            let mut buf = [0x5au8; 4];
            assert_eq!(reader.try_snapshot(&mut buf, 1), Err(REFUSAL_ABORTED));
            assert_eq!(buf, [0u8; 4]);
        }
        seq.epoch.store(1, Ordering::SeqCst);
        seq.version.store(0, Ordering::SeqCst);
        {
            let (mut writer, reader) = seq.split();
            assert_eq!(writer.try_publish(&[]), Err(REFUSAL_DATA_LOSS));
            let mut buf = [0x5au8; 4];
            assert_eq!(reader.try_snapshot(&mut buf, 1), Err(REFUSAL_ABORTED));
            assert_eq!(buf, [0u8; 4]);
        }
        Ok(())
    }

    #[test]
    fn seqlock_fences_incomplete_wrap_and_final_versions() -> Result<(), RefusalCode> {
        epoch_wrap_and_terminal([0, 1, 2, 3])?;
        let mut seq = SeqLockCopy::<3>::try_new()?;
        {
            let (mut writer, _) = seq.split();
            writer.try_publish(b"ABCDxyz")?;
        }
        assert_eq!(
            seq.words.last().map(|w| w.load(Ordering::SeqCst)),
            Some(u32::from_le_bytes(*b"xyz\0"))
        );
        {
            let (mut writer, _) = seq.split();
            writer.try_publish(b"?")?;
        }
        assert_eq!(seq.words.last().map(|w| w.load(Ordering::SeqCst)), Some(0));
        seq.words
            .first()
            .ok_or(REFUSAL_INVALID_ARGUMENT)?
            .store(9, Ordering::SeqCst);
        let mut out = [0x5a; 10];
        assert_eq!(seq.try_snapshot(&mut out, 1), Err(REFUSAL_DATA_LOSS));
        assert_eq!(out, [0; 10]);
        Ok(())
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(10)]
    fn kani_seqlock_version_exhaustion() {
        assert!(epoch_wrap_and_terminal(kani::any()).is_ok());
    }

    fn counter(start: u64) -> Result<(), RefusalCode> {
        let counter = PortableCounter64::new(start);
        assert_eq!(counter.try_load()?, start);
        let n = counter.try_issue_nonzero()?;
        assert_eq!(n, start.max(1));
        assert_eq!(counter.try_load()?, n.saturating_add(1));
        if n == u64::MAX {
            assert_eq!(counter.try_issue_nonzero(), Err(REFUSAL_RESOURCE_EXHAUSTED));
            assert_eq!(counter.try_issue_nonzero(), Err(REFUSAL_RESOURCE_EXHAUSTED));
        } else {
            assert_eq!(counter.try_issue_nonzero()?, n.wrapping_add(1));
        }
        Ok(())
    }

    #[test]
    fn counter_carry_exhaustion_and_contention() -> Result<(), RefusalCode> {
        for n in [0, 1, u64::from(u32::MAX), u64::MAX - 1, u64::MAX] {
            counter(n)?;
        }
        let busy = PortableCounter64::new(5);
        busy.gate.store(1, Ordering::Relaxed);
        assert_eq!(busy.try_load(), Err(REFUSAL_ABORTED));
        assert_eq!(busy.try_issue_nonzero(), Err(REFUSAL_ABORTED));
        Ok(())
    }

    #[cfg(kani)]
    #[kani::proof]
    fn kani_counter64_no_wrap() {
        assert!(counter(kani::any()).is_ok());
    }
}
