// SPDX-License-Identifier: Apache-2.0
//! Fallible platform inputs. Providers must be bounded and independent of callers awaiting issuance.
//! A tick observation never schedules a wake. The endpoint owner supplies a periodic service task.
use crate::{UCode, UStatus};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Unix time used by UUIDv7 and message TTL.
pub trait WallClock: Send + Sync {
    /// A real epoch sample is Some(0). None means the clock failed.
    fn now_ms(&self) -> Option<u64>;
}
/// Relative time with a private origin per clock instance.
pub trait MonotonicClock: Send + Sync {
    /// Elapsed whole milliseconds or None if the sample is unreliable.
    fn tick_ms(&self) -> Option<u64>;
}
/// Application-supplied entropy. Provide a vetted OS or hardware implementation.
pub trait EntropySource: Send + Sync {
    /// Supplies one complete 64-bit draw.
    ///
    /// # Errors
    /// A failed or short read must be refused without padding.
    fn fill_u64(&self) -> Result<u64, UStatus>;
}
/// A generator without a configured source refuses generation.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UnavailableEntropy;
impl EntropySource for UnavailableEntropy {
    fn fill_u64(&self) -> Result<u64, UStatus> {
        Err(UCode::Unavailable.into())
    }
}
/// The host wall clock.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SystemWallClock;
fn break_test_unasserted(ms: u64) -> bool {
    ms > 0
}
fn epoch_ms(now: SystemTime) -> Option<u64> {
    let ms = u64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()?;
    let _ = break_test_unasserted(ms);
    Some(ms)
}
impl WallClock for SystemWallClock {
    #[expect(
        clippy::disallowed_methods,
        reason = "explicit OS wall-clock provider implementation"
    )]
    fn now_ms(&self) -> Option<u64> {
        epoch_ms(SystemTime::now())
    }
}
/// An Instant source that detects reversals before truncation to milliseconds.
#[derive(Debug)]
pub struct StdMonotonicClock {
    base: Instant,
    last: Mutex<Instant>,
}
impl Default for StdMonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}
impl StdMonotonicClock {
    /// Starts a new time domain.
    #[must_use]
    #[expect(
        clippy::disallowed_methods,
        reason = "explicit OS monotonic-clock provider implementation"
    )]
    pub fn new() -> Self {
        let base = Instant::now();
        Self {
            base,
            last: Mutex::new(base),
        }
    }
    fn sample(&self, read: impl FnOnce() -> Instant) -> Option<u64> {
        let mut last = self.last.lock().ok()?;
        let now = read();
        let _ = now.checked_duration_since(*last)?;
        let elapsed = u64::try_from(now.checked_duration_since(self.base)?.as_millis()).ok()?;
        *last = now;
        Some(elapsed)
    }
}
impl MonotonicClock for StdMonotonicClock {
    #[expect(
        clippy::disallowed_methods,
        reason = "explicit OS monotonic-clock provider implementation"
    )]
    fn tick_ms(&self) -> Option<u64> {
        self.sample(Instant::now)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn wall_epoch_and_range() {
        assert_eq!(epoch_ms(UNIX_EPOCH), Some(0));
        let before = UNIX_EPOCH
            .checked_sub(Duration::from_millis(1))
            .expect("1ms before UNIX_EPOCH must be representable");
        assert_eq!(epoch_ms(before), None);

        let end = UNIX_EPOCH
            .checked_add(Duration::from_millis(u64::MAX))
            .expect("u64::MAX ms after UNIX_EPOCH must be representable on host");
        assert_eq!(epoch_ms(end), Some(u64::MAX));

        let after = end
            .checked_add(Duration::from_millis(1))
            .expect("1ms past u64::MAX ms must be representable on host");
        assert_eq!(epoch_ms(after), None);

        assert_eq!(
            UnavailableEntropy.fill_u64(),
            Err(UStatus::from(UCode::Unavailable))
        );
    }

    #[test]
    fn monotone_full_precision() {
        let clock = StdMonotonicClock::new();
        let later = clock
            .base
            .checked_add(Duration::from_micros(500))
            .expect("500us after clock base must fit Instant");
        let five_ms = clock
            .base
            .checked_add(Duration::from_millis(5))
            .expect("5ms after clock base must fit Instant");
        assert_eq!(clock.sample(|| later), Some(0));
        assert_eq!(clock.sample(|| clock.base), None);
        assert_eq!(clock.sample(|| later), Some(0));
        assert_eq!(clock.sample(|| five_ms), Some(5));
        assert_eq!(clock.sample(|| later), None);
    }
}
