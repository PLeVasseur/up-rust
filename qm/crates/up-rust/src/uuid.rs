// SPDX-License-Identifier: Apache-2.0
//! A hosted UUIDv7 generator over the proved issuer.

use crate::platform::{EntropySource, SystemWallClock, UnavailableEntropy, WallClock};
use std::sync::{Arc, Condvar, Mutex};
use up_core::status::UCode;
use up_core::uuid::{UUID, UuidIssuer};

use crate::status::UStatus;

/// 62-bit mask of the UUIDv7 entropy field.
const ENTROPY_MASK: u64 = (1 << 62) - 1;

/// One serialized UUIDv7 issuer. The default has no entropy provider.
/// Generation fails closed until the application supplies a source.
/// Counter exhaustion and clock rollback are reported without retry.
///
/// ```
/// use std::sync::Arc;
/// use up_rust::{UStatus, UuidGenerator};
/// // Deterministic inputs for this example. Supply a real clock and vetted entropy in production.
/// struct ExampleInputs;
/// impl up_rust::platform::WallClock for ExampleInputs {
///     fn now_ms(&self) -> Option<u64> { Some(1_700_000_000_000) }
/// }
/// impl up_rust::platform::EntropySource for ExampleInputs {
///     fn fill_u64(&self) -> Result<u64, UStatus> { Ok(42) }
/// }
/// let ids = UuidGenerator::with_providers(Arc::new(ExampleInputs), Arc::new(ExampleInputs));
/// let mut previous = ids.generate()?;
/// for _ in 0..100 {
///     let next = ids.generate()?;
///     assert!(next.is_uprotocol());
///     assert!(next > previous);
///     previous = next;
/// }
/// assert_eq!(ids.issued()?, 101);
/// # Ok::<(), UStatus>(())
/// ```
///
/// A generator owns a unique monotonic issuer and cannot be cloned:
///
/// ```compile_fail,E0599
/// use up_rust::UuidGenerator;
///
/// let ids = UuidGenerator::new();
/// let _dup = ids.clone();
/// ```
pub struct UuidGenerator {
    state: Mutex<State>,
    ready: Condvar,
    wall: Arc<dyn WallClock>,
    entropy: Arc<dyn EntropySource>,
}
struct State {
    issuer: UuidIssuer,
    #[expect(
        clippy::disallowed_types,
        reason = "same-thread reentrancy guard for UuidGenerator"
    )]
    owner: Option<std::thread::ThreadId>,
    fenced: bool,
}
struct Turn<'a> {
    generator: &'a UuidGenerator,
    completed: bool,
    released: bool,
}
impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if self.released {
            self.generator.ready.notify_one();
            return;
        }
        let mut wake_all = true;
        if let Ok(mut state) = self.generator.state.lock() {
            state.owner = None;
            state.fenced |= !self.completed && std::thread::panicking();
            wake_all = state.fenced;
        }
        if wake_all {
            self.generator.ready.notify_all();
        } else {
            self.generator.ready.notify_one();
        }
    }
}
impl std::fmt::Debug for UuidGenerator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UuidGenerator(..)")
    }
}
impl UuidGenerator {
    /// Empty issuer without entropy. Generation returns Unavailable.
    #[must_use]
    pub fn new() -> Self {
        Self::from_issuer(UuidIssuer::empty())
    }
    /// Resume without entropy. Generation returns Unavailable.
    #[must_use]
    pub fn from_issuer(issuer: UuidIssuer) -> Self {
        Self::from_issuer_with_providers(
            issuer,
            Arc::new(SystemWallClock),
            Arc::new(UnavailableEntropy),
        )
    }
    /// Empty issuer using the supplied platform sources.
    #[must_use]
    pub fn with_providers(wall: Arc<dyn WallClock>, entropy: Arc<dyn EntropySource>) -> Self {
        Self::from_issuer_with_providers(UuidIssuer::empty(), wall, entropy)
    }
    /// Resume the one live issuer with explicit platform sources.
    #[must_use]
    pub fn from_issuer_with_providers(
        issuer: UuidIssuer,
        wall: Arc<dyn WallClock>,
        entropy: Arc<dyn EntropySource>,
    ) -> Self {
        Self {
            state: Mutex::new(State {
                issuer,
                owner: None,
                fenced: false,
            }),
            ready: Condvar::new(),
            wall,
            entropy,
        }
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "same-thread reentrancy guard for UuidGenerator"
    )]
    fn enter(&self) -> Result<Turn<'_>, UStatus> {
        let id = std::thread::current().id();
        let mut state = self.state.lock().map_err(|_| UCode::Internal)?;
        while let Some(owner) = state.owner {
            if owner == id {
                return Err(UCode::Aborted.into());
            }
            state = self.ready.wait(state).map_err(|_| UCode::Internal)?;
        }
        if state.fenced {
            return Err(UCode::Internal.into());
        }
        state.owner = Some(id);
        Ok(Turn {
            generator: self,
            completed: false,
            released: false,
        })
    }
    /// The next UUIDv7. Providers run in issuance order outside the lock.
    ///
    /// # Errors
    /// Propagates entropy failures, unavailable time, rollback, range and sequence errors.
    /// Recursive generation fails with Aborted. An unwinding provider fences the issuer.
    pub fn generate(&self) -> Result<UUID, UStatus> {
        let mut turn = self.enter()?;
        let result = self.issue(&mut turn);
        turn.completed = true;
        result
    }
    fn issue(&self, turn: &mut Turn<'_>) -> Result<UUID, UStatus> {
        let bits = self.entropy.fill_u64().map_err(UStatus::for_refusal)? & ENTROPY_MASK;
        let now = self.wall.now_ms().ok_or(UCode::FailedPrecondition)?;
        let mut state = self.state.lock().map_err(|_| UCode::Internal)?;
        let revision = state.issuer.revision();
        let issued = state.issuer.issue(revision, now, bits);
        state.owner = None;
        turn.released = true;
        Ok(issued?)
    }
    /// Number of successful issuances.
    ///
    /// # Errors
    ///
    /// `INTERNAL` if the internal generator lock is poisoned.
    pub fn issued(&self) -> Result<u64, UStatus> {
        self.state
            .lock()
            .map(|state| state.issuer.revision())
            .map_err(|_| UStatus::from(UCode::Internal))
    }
    /// Recover the issuer for persistence.
    ///
    /// # Errors
    /// A poisoned or fenced issuer cannot be resumed.
    pub fn into_issuer(self) -> Result<UuidIssuer, UStatus> {
        let state = self.state.into_inner().map_err(|_| UCode::Internal)?;
        if state.fenced {
            return Err(UCode::Internal.into());
        }
        Ok(state.issuer)
    }
}
impl Default for UuidGenerator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Clock(Mutex<Option<u64>>);
    impl WallClock for Clock {
        fn now_ms(&self) -> Option<u64> {
            *self.0.lock().ok()?
        }
    }
    impl Clock {
        fn set(&self, value: Option<u64>) {
            *self.0.lock().expect("test clock mutex not poisoned") = value;
        }
    }
    struct Draw(Result<u64, UStatus>);
    impl EntropySource for Draw {
        fn fill_u64(&self) -> Result<u64, UStatus> {
            self.0.clone()
        }
    }
    fn refusal(ids: &UuidGenerator) -> Option<UCode> {
        ids.generate().err().and_then(|e| e.canonical_code())
    }
    #[test]
    fn successful_generation_during_ambient_unwind_does_not_fence() -> Result<(), UStatus> {
        struct Issue<'a>(&'a UuidGenerator);
        impl Drop for Issue<'_> {
            fn drop(&mut self) {
                let _ = self.0.generate();
            }
        }
        let ids = UuidGenerator::with_providers(
            Arc::new(Clock(Mutex::new(Some(100)))),
            Arc::new(Draw(Ok(5))),
        );
        let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _issue = Issue(&ids);
            std::panic::resume_unwind(Box::new("ambient"));
        }));
        assert!(error.is_err());
        assert_eq!(ids.issued()?, 1);
        let _ = ids.generate()?;
        assert_eq!(ids.issued()?, 2);
        Ok(())
    }
    #[test]
    fn defaults_fail_closed() {
        for ids in [
            UuidGenerator::new(),
            UuidGenerator::default(),
            UuidGenerator::from_issuer(UuidIssuer::empty()),
        ] {
            assert_eq!(refusal(&ids), Some(UCode::Unavailable));
            assert_eq!(ids.issued(), Ok(0));
            assert_eq!(format!("{ids:?}"), "UuidGenerator(..)");
        }
    }
    #[test]
    fn draw_failure_is_atomic() -> Result<(), UStatus> {
        struct Draws(AtomicUsize);
        impl EntropySource for Draws {
            fn fill_u64(&self) -> Result<u64, UStatus> {
                u64::try_from(self.0.fetch_add(1, Ordering::SeqCst))
                    .map_err(|_| UCode::Internal.into())
            }
        }
        let wall = Arc::new(Clock(Mutex::new(None)));
        let ids = UuidGenerator::with_providers(wall.clone(), Arc::new(Draws(AtomicUsize::new(0))));
        assert_eq!(refusal(&ids), Some(UCode::FailedPrecondition));
        assert_eq!(ids.issued()?, 0);
        wall.set(Some(0));
        assert_eq!(ids.generate()?.lsb() & ENTROPY_MASK, 1);
        let vendor = UStatus::with_details(
            crate::UStatusCode::from_raw(-17),
            Some(String::new()),
            vec![vec![42], vec![]],
        );
        let failures = [
            (UStatus::ok(), UStatus::from(UCode::Internal)),
            (vendor.clone(), vendor),
        ];
        for (bad, expected) in failures {
            let ids = UuidGenerator::with_providers(wall.clone(), Arc::new(Draw(Err(bad))));
            assert_eq!(ids.generate(), Err(expected));
            assert_eq!(ids.issued()?, 0);
        }
        Ok(())
    }
    #[test]
    fn v7_mask_rollback_resume_and_limit() -> Result<(), UStatus> {
        let clock = Arc::new(Clock(Mutex::new(Some(1000))));
        let draw = Arc::new(Draw(Ok(u64::MAX)));
        let ids = UuidGenerator::with_providers(clock.clone(), draw.clone());
        let mut prior = ids.generate()?;
        assert_eq!(prior.lsb() & ENTROPY_MASK, ENTROPY_MASK);
        for _ in 0..3 {
            let next = ids.generate()?;
            assert!(next.is_uprotocol());
            assert!(next > prior);
            prior = next;
        }
        // Jump straight to the 12-bit per-millisecond counter boundary via resume(4094).
        let boundary = up_core::uuid::UuidV7State::new(1000, 4094, 0)?;
        let ids = UuidGenerator::from_issuer_with_providers(
            UuidIssuer::resume(boundary, 4095)?,
            clock.clone(),
            draw.clone(),
        );
        prior = ids.generate()?;
        assert!(prior.is_uprotocol());
        assert_eq!(ids.issued()?, 4096);
        assert_eq!(refusal(&ids), Some(UCode::ResourceExhausted));
        clock.set(Some(999));
        assert_eq!(refusal(&ids), Some(UCode::FailedPrecondition));
        clock.set(Some(1 << 48));
        assert_eq!(refusal(&ids), Some(UCode::OutOfRange));
        assert_eq!(ids.issued()?, 4096);
        let ids = UuidGenerator::from_issuer_with_providers(
            ids.into_issuer()?,
            clock.clone(),
            draw.clone(),
        );
        clock.set(Some(1001));
        assert!(ids.generate()? > prior);
        assert_eq!(ids.issued()?, 4097);
        let state = up_core::uuid::UuidV7State::new(1001, 0, 0)?;
        let issuer = UuidIssuer::resume(state, u64::MAX)?;
        let full = UuidGenerator::from_issuer_with_providers(issuer, clock, draw);
        assert!(full.generate().is_err());
        assert_eq!(full.issued()?, u64::MAX);
        Ok(())
    }
    #[test]
    fn panic_fences_resumption() {
        struct Broken;
        impl EntropySource for Broken {
            fn fill_u64(&self) -> Result<u64, UStatus> {
                std::panic::resume_unwind(Box::new("provider"))
            }
        }
        let ids = UuidGenerator::with_providers(Arc::new(SystemWallClock), Arc::new(Broken));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ids.generate())).is_err());
        assert_eq!(refusal(&ids), Some(UCode::Internal));
        assert_eq!(ids.issued(), Ok(0));
        assert!(ids.into_issuer().is_err());
    }

    #[test]
    fn poisoned_state_lock_fails_closed_everywhere() {
        let ids = UuidGenerator::with_providers(
            Arc::new(Clock(Mutex::new(Some(100)))),
            Arc::new(Draw(Ok(5))),
        );
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = ids.state.lock().expect("unpoisoned");
            std::panic::resume_unwind(Box::new("poison state lock"));
        }));
        assert_eq!(ids.issued(), Err(UStatus::from(UCode::Internal)));
        assert_eq!(refusal(&ids), Some(UCode::Internal));
        assert_eq!(
            ids.into_issuer().err().and_then(|s| s.canonical_code()),
            Some(UCode::Internal)
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn system_wall_clock_issues_200_strictly_increasing_uprotocol_uuids() -> Result<(), UStatus> {
        let ids = UuidGenerator::with_providers(Arc::new(SystemWallClock), Arc::new(Draw(Ok(42))));
        let mut prev = ids.generate()?;
        assert!(prev.is_uprotocol());
        for _ in 1..200 {
            let next = ids.generate()?;
            assert!(next.is_uprotocol());
            assert!(next > prev);
            prev = next;
        }
        assert_eq!(ids.issued()?, 200);
        Ok(())
    }
}
