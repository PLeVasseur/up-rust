// SPDX-License-Identifier: Apache-2.0
//! UUIDv7 fields and one retained, monotonic issuer (`V7`, `V7.next?`,
//! `issue?` and `commit` of `Spec/Basics/UUID.lean`).

use super::{UuidError, COUNTER_MAX, ENTROPY_LIMIT, UNIX_MS_LIMIT, UUID};
use crate::time::{Entropy62, EpochMs};

/// UUIDv7 fields (`V7`): 48 bits of Unix milliseconds, a 12-bit counter
/// (`rand_a`) and 62 bits of entropy (`rand_b`). Private, so always in width.
///
/// It is deliberately neither `Copy` nor `Clone`, like [`UuidIssuer`]: a state
/// handed to [`UuidIssuer::resume`] is moved into that issuer, and
/// [`UuidIssuer::newest`] lends the retained state instead of copying it.
/// Persist [`UuidV7State::unix_ms`], [`UuidV7State::counter`] and
/// [`UuidV7State::entropy`] and rebuild with [`UuidV7State::new`].
///
/// ```compile_fail,E0599
/// use up_core::uuid::UuidV7State;
///
/// let state = UuidV7State::new(1000, 5, 42).expect("in range");
/// let fork = state.clone(); // error: `UuidV7State` is not `Clone`
/// ```
#[cfg_attr(not(charon), derive(Debug))]
#[must_use]
pub struct UuidV7State {
    unix_time_ms: u64,
    sequence: u16,
    random_bits: u64,
}

impl PartialEq for UuidV7State {
    fn eq(&self, other: &Self) -> bool {
        self.unix_time_ms == other.unix_time_ms
            && self.sequence == other.sequence
            && self.random_bits == other.random_bits
    }
}

impl Eq for UuidV7State {}

impl UuidV7State {
    /// The state with these fields, if each fits its width.
    ///
    /// # Errors
    ///
    /// [`UuidError::OutOfRange`] when `unix_ms >= 2^48`, `counter > 4095` or
    /// `entropy >= 2^62`.
    ///
    /// ```
    /// use up_core::uuid::{UuidError, UuidV7State};
    ///
    /// let state = UuidV7State::new(1000, 5, 42)?;
    /// assert_eq!((state.unix_ms(), state.counter(), state.entropy()), (1000, 5, 42));
    /// assert_eq!(UuidV7State::new(1 << 48, 0, 0), Err(UuidError::OutOfRange));
    /// # Ok::<(), UuidError>(())
    /// ```
    #[must_use = "the state, or why a field is out of range"]
    pub const fn new(unix_ms: u64, counter: u16, entropy: u64) -> Result<UuidV7State, UuidError> {
        if unix_ms < UNIX_MS_LIMIT && counter <= COUNTER_MAX && entropy < ENTROPY_LIMIT {
            Ok(UuidV7State {
                unix_time_ms: unix_ms,
                sequence: counter,
                random_bits: entropy,
            })
        } else {
            Err(UuidError::OutOfRange)
        }
    }

    /// Unix milliseconds (48 bits).
    #[must_use]
    pub const fn unix_ms(&self) -> u64 {
        self.unix_time_ms
    }

    /// The per-millisecond counter (12 bits).
    #[must_use]
    pub const fn counter(&self) -> u16 {
        self.sequence
    }

    /// The entropy (62 bits).
    #[must_use]
    pub const fn entropy(&self) -> u64 {
        self.random_bits
    }

    /// Lay out 48 time bits, `0111`, 12 counter bits, `10` and 62 entropy
    /// bits (`V7.pack`).
    ///
    /// ```
    /// use up_core::uuid::{UuidError, UuidV7State};
    ///
    /// let state = UuidV7State::new(1000, 5, 42)?;
    /// let id = state.to_uuid();
    /// assert!(id.is_uprotocol());
    /// assert!(&id.to_hyphenated() == b"00000000-03e8-7005-8000-00000000002a");
    /// # Ok::<(), UuidError>(())
    /// ```
    #[must_use = "the packed UUIDv7"]
    pub const fn to_uuid(&self) -> UUID {
        UUID::from_words(
            (self.unix_time_ms << 16) | 0x7000 | self.sequence as u64,
            (0b10 << 62) | self.random_bits,
        )
    }

    /// One monotonic issuer step (`V7.next?`): a later millisecond restarts
    /// the counter and the same millisecond increments it.
    ///
    /// # Errors
    ///
    /// [`UuidError::OutOfRange`] for an out-of-range sample,
    /// [`UuidError::ClockRollback`] when `now_ms` is behind this state, and
    /// [`UuidError::CounterExhausted`] when the counter cannot advance.
    #[must_use = "the next state, or why none is issued"]
    pub const fn next(&self, now_ms: u64, entropy: u64) -> Result<UuidV7State, UuidError> {
        if now_ms >= UNIX_MS_LIMIT || entropy >= ENTROPY_LIMIT {
            Err(UuidError::OutOfRange)
        } else if self.unix_time_ms < now_ms {
            Ok(UuidV7State {
                unix_time_ms: now_ms,
                sequence: 0,
                random_bits: entropy,
            })
        } else if now_ms != self.unix_time_ms {
            Err(UuidError::ClockRollback)
        } else if self.sequence < COUNTER_MAX {
            Ok(UuidV7State {
                unix_time_ms: now_ms,
                // Cannot wrap: `sequence < 4095`.
                sequence: self.sequence.wrapping_add(1),
                random_bits: entropy,
            })
        } else {
            Err(UuidError::CounterExhausted)
        }
    }
}

/// One issuer's retained state (`History`): its newest [`UuidV7State`] and
/// its revision, the number of UUIDs issued. Preserving both lets it resume.
///
/// It is deliberately neither `Copy` nor `Clone`, and neither is its
/// [`UuidV7State`]: a fork would issue duplicate UUIDs. [`UuidIssuer::resume`]
/// is the one sanctioned way to rebuild an issuer from preserved fields; keep
/// a single live issuer per identity.
///
/// ```
/// use up_core::uuid::{UuidError, UuidV7State};
/// use up_core::UuidIssuer;
///
/// let mut issuer = UuidIssuer::empty();
/// let first = issuer.issue(0, 1000, 7).expect("issued");
/// let second = issuer.issue(1, 1000, 9).expect("issued");
/// assert!(first < second);
/// assert_eq!(issuer.revision(), 2);
/// assert_eq!(issuer.issue(1, 1001, 0), Err(UuidError::StaleRevision));
/// assert_eq!(issuer.issue(2, 999, 0), Err(UuidError::ClockRollback));
/// assert_eq!(issuer.revision(), 2);
///
/// // Persist the newest fields and the revision, then resume elsewhere.
/// let newest = issuer.newest().expect("issued twice");
/// let saved = (newest.unix_ms(), newest.counter(), newest.entropy(), issuer.revision());
/// let state = UuidV7State::new(saved.0, saved.1, saved.2).expect("in range");
/// let mut resumed = UuidIssuer::resume(state, saved.3).expect("nonzero revision");
/// assert!(resumed.issue(2, 1000, 0).expect("issued") > second);
/// ```
#[cfg_attr(not(charon), derive(Debug))]
#[must_use]
pub struct UuidIssuer {
    last_issued: Option<UuidV7State>,
    issued_count: u64,
}

impl UuidIssuer {
    /// All-zero empty issuer matching [`Self::empty`], suitable for `.bss` static placement.
    pub const EMPTY: Self = Self::empty();

    /// An issuer that has issued nothing.
    #[must_use = "a new issuer"]
    pub const fn empty() -> UuidIssuer {
        UuidIssuer {
            last_issued: None,
            issued_count: 0,
        }
    }

    /// Resume from a preserved newest state and nonzero revision.
    ///
    /// # Errors
    ///
    /// [`UuidError::StaleRevision`] when `revision` is zero: a resumed issuer
    /// has issued at least its newest state.
    #[must_use = "the resumed issuer, or why it cannot resume"]
    pub const fn resume(newest: UuidV7State, revision: u64) -> Result<UuidIssuer, UuidError> {
        if revision == 0 {
            Err(UuidError::StaleRevision)
        } else {
            Ok(UuidIssuer {
                last_issued: Some(newest),
                issued_count: revision,
            })
        }
    }

    /// The newest issued state, if any, borrowed from the issuer.
    ///
    /// ```
    /// use up_core::uuid::UuidV7State;
    /// use up_core::UuidIssuer;
    ///
    /// let mut issuer = UuidIssuer::empty();
    /// assert!(issuer.newest().is_none());
    /// let id = issuer.issue(0, 1000, 7).expect("issued");
    /// assert_eq!(issuer.newest().map(UuidV7State::to_uuid), Some(id));
    /// ```
    #[must_use]
    pub const fn newest(&self) -> Option<&UuidV7State> {
        match &self.last_issued {
            Some(state) => Some(state),
            None => None,
        }
    }

    /// The number of UUIDs issued.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.issued_count
    }

    /// Creation timestamp of the newest issued UUID, if any.
    #[must_use]
    pub const fn last_issued_at(&self) -> Option<EpochMs> {
        match &self.last_issued {
            Some(state) => Some(EpochMs::from_millis(state.unix_time_ms)),
            None => None,
        }
    }

    /// Issue the next UUIDv7 using typed [`EpochMs`] and [`Entropy62`] without
    /// manual revision tracking.
    ///
    /// Swapping `now` and `entropy`, or passing [`MonoMs`](crate::time::MonoMs),
    /// does not compile:
    ///
    /// ```compile_fail,E0308
    /// use up_core::time::{Entropy62, EpochMs};
    /// use up_core::UuidIssuer;
    ///
    /// let mut issuer = UuidIssuer::empty();
    /// let _ = issuer.issue_next(Entropy62::from_u64_masked(7), EpochMs::from_millis(1000));
    /// ```
    ///
    /// ```compile_fail,E0308
    /// use up_core::time::{Entropy62, MonoMs};
    /// use up_core::UuidIssuer;
    ///
    /// let mut issuer = UuidIssuer::empty();
    /// let _ = issuer.issue_next(MonoMs::from_millis(1000), Entropy62::from_u64_masked(7));
    /// ```
    ///
    /// # Errors
    ///
    /// [`UuidError::OutOfRange`] when `now >= 2^48` or the revision counter
    /// cannot advance, [`UuidError::ClockRollback`] when `now` precedes
    /// [`Self::last_issued_at`], and [`UuidError::CounterExhausted`] after
    /// 4,096 IDs in the same millisecond.
    #[must_use = "the issued UUID, or why none was issued"]
    pub fn issue_next(&mut self, now: EpochMs, entropy: Entropy62) -> Result<UUID, UuidError> {
        let revision = self.issued_count;
        self.issue(revision, now.as_millis(), entropy.as_u64())
    }

    /// Issue the next UUIDv7 from an 8-byte big-endian hardware TRNG draw
    /// (`Entropy.fromBytes .basicsV7`, masking the top 2 bits to 62 bits).
    ///
    /// # Errors
    ///
    /// As [`Self::issue_next`].
    #[must_use = "the issued UUID, or why none was issued"]
    pub fn issue_from_bytes(
        &mut self,
        now: EpochMs,
        entropy_bytes: [u8; 8],
    ) -> Result<UUID, UuidError> {
        self.issue_next(now, Entropy62::from_be_bytes(entropy_bytes))
    }

    /// Issue the next UUIDv7 and retain it (`issue?`, then `commit`). Any
    /// refusal issues nothing and leaves the issuer unchanged.
    ///
    /// # Errors
    ///
    /// [`UuidError::StaleRevision`] unless `revision` is the current
    /// revision, [`UuidError::OutOfRange`] when the revision cannot advance
    /// or a sample is out of range, and every error of [`UuidV7State::next`].
    #[must_use = "the issued UUID, or why none was issued"]
    pub fn issue(&mut self, revision: u64, now_ms: u64, entropy: u64) -> Result<UUID, UuidError> {
        if revision != self.issued_count {
            return Err(UuidError::StaleRevision);
        }
        let Some(advanced) = self.issued_count.checked_add(1) else {
            return Err(UuidError::OutOfRange);
        };
        if now_ms >= UNIX_MS_LIMIT || entropy >= ENTROPY_LIMIT {
            return Err(UuidError::OutOfRange);
        }
        let state = match &self.last_issued {
            None => UuidV7State {
                unix_time_ms: now_ms,
                sequence: 0,
                random_bits: entropy,
            },
            Some(previous) => match previous.next(now_ms, entropy) {
                Ok(state) => state,
                Err(e) => return Err(e),
            },
        };
        let id = state.to_uuid();
        self.last_issued = Some(state);
        self.issued_count = advanced;
        Ok(id)
    }
}
