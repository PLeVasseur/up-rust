/********************************************************************************
 * Copyright (c) 2026 Contributors to the Eclipse Foundation
 *
 * See the NOTICE file(s) distributed with this work for additional
 * information regarding copyright ownership.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Apache License Version 2.0 which is available at
 * https://www.apache.org/licenses/LICENSE-2.0
 *
 * SPDX-License-Identifier: Apache-2.0
 ********************************************************************************/

//! The MCU backend's clock, wait and alarm decisions, as pure functions.
//!
//! The backend (`mcu.rs`, `wait.rs`, `m7.rs`, `rv32.rs`) reads its device and
//! its boot state and acts on the result; these functions only decide. They
//! touch no device, static, cell or interrupt mask, and call nothing but the
//! closures they are given and, for the dispatch, the deadline service's pure
//! retry arithmetic (`WaitRequest::retry_from` and `WaitRequest::retry_at`).
//! So they are compiled twice: with the MCU backend,
//! as `platform::mcu::decision`, and into every host test build, as
//! `platform::mcu_decision`, where their unit tests run. Nothing here has run
//! on MCU hardware or an emulator.

use crate::platform::{ClockError, Monotonic, WaitResult};
use crate::transport::deadline_monitor::WaitRequest;

/// Decides one monotonic read of the MCU backend (`Native::try_now`).
///
/// `booted` is whether the boot entry has completed. `held_ns` is the highest
/// reading the backend has accepted so far. `device_ns` reads the device and
/// converts its ticks to nanoseconds, giving `None` when that does not fit
/// `u64`; it is called only after boot.
///
/// Before boot the result is [`ClockError::NotReady`] and the device is not
/// read. A conversion overflow gives [`ClockError::OutOfRange`]. A reading
/// below `held_ns` gives [`ClockError::SteppedBack`]: the held value is never
/// returned in place of a reading. Otherwise the reading is returned, and the
/// caller raises its held value to it (it is at or above `held_ns`, so that is
/// exactly what `max(held_ns, reading)`, the latch of `Native::now`, gives).
pub(crate) fn read(
    booted: bool,
    held_ns: u64,
    device_ns: impl FnOnce() -> Option<u64>,
) -> Result<Monotonic, ClockError> {
    if !booted {
        return Err(ClockError::NotReady);
    }
    let reading = device_ns().ok_or(ClockError::OutOfRange)?;
    if reading < held_ns {
        return Err(ClockError::SteppedBack);
    }
    Ok(Monotonic(reading))
}

/// AN500 FPGAIO ticks (25 MHz, 40 ns each) in nanoseconds, or `None` when the
/// product does not fit `u64`. Checked: no wrap, no saturation, no panic.
#[cfg(any(test, up_rust_native32_model = "cortex-m7-an500"))]
pub(crate) fn m7_ticks_to_ns(ticks: u64) -> Option<u64> {
    ticks.checked_mul(40)
}

/// SiFive E `mtime` ticks (32768 Hz) in nanoseconds, rounded down, or `None`
/// when the result does not fit `u64`. Whole seconds and the fraction are
/// converted separately, as before; every step is checked.
#[cfg(any(test, up_rust_native32_model = "riscv32-sifive-e"))]
pub(crate) fn rv32_ticks_to_ns(ticks: u64) -> Option<u64> {
    let whole = (ticks >> 15).checked_mul(1_000_000_000)?;
    let fraction = (ticks & 32767).checked_mul(1_000_000_000)? >> 15;
    whole.checked_add(fraction)
}

/// The MCU wall clock (`Native::unix_time_ms`): the boot entry's Unix time plus
/// the whole milliseconds since the boot reading `start_ns`.
///
/// `read` is the backend's own monotonic read (`Native::try_now`). A failed
/// read gives `None`, as an absent boot time or an overflow does; no time is
/// derived from anything but a successful reading.
pub(crate) fn unix_time_ms(
    read: Result<Monotonic, ClockError>,
    boot_unix_ms: Option<u64>,
    start_ns: u64,
) -> Option<u64> {
    let now = read.ok()?.0;
    boot_unix_ms?.checked_add(now.saturating_sub(start_ns) / 1_000_000)
}

/// The deadline check of one pass of the thread-mode wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Deadline {
    /// No deadline, or a reading before it.
    Open,
    /// A reading at or after the deadline.
    Passed,
    /// The read failed: the wait cannot know whether its deadline has passed.
    ReadFailed,
}

/// Checks `deadline` against one read of the backend's clock.
///
/// Without a deadline nothing is read. With one, `read` is called once.
pub(crate) fn deadline(
    deadline: Option<Monotonic>,
    read: impl FnOnce() -> Result<Monotonic, ClockError>,
) -> Deadline {
    let Some(deadline) = deadline else {
        return Deadline::Open;
    };
    match read() {
        Ok(now) if now.0 >= deadline.0 => Deadline::Passed,
        Ok(_) => Deadline::Open,
        Err(_) => Deadline::ReadFailed,
    }
}

/// Whether the thread-mode wait ends, and with what, given what one pass saw.
///
/// A notification or a changed word gives [`WaitResult::Returned`], before
/// anything else. Otherwise a passed deadline gives [`WaitResult::TimedOut`],
/// and a failed read gives [`WaitResult::Returned`]: the wait does not sleep on
/// an unknown time, and its caller rechecks. `None`: keep waiting.
pub(crate) fn wait_end(notified: bool, changed: bool, deadline: Deadline) -> Option<WaitResult> {
    if notified || changed {
        return Some(WaitResult::Returned);
    }
    match deadline {
        Deadline::Open => None,
        Deadline::Passed => Some(WaitResult::TimedOut),
        Deadline::ReadFailed => Some(WaitResult::Returned),
    }
}

/// What `rearm` does after its first read of the backend's own clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rearm {
    /// The read gave a time. Pend the dispatch first if `pend`, then arm the
    /// alarm for `due` (`u64::MAX` disarms it). This is the rule as before.
    Arm {
        /// The earliest service or waiter time.
        due: u64,
        /// A request is recorded, or `due` is not after the reading.
        pend: bool,
    },
    /// The read failed and a request is recorded: pend the dispatch, arm nothing.
    Pend,
    /// The read failed and no request is recorded: arm the bounded retry from
    /// raw device ticks (`device::arm_retry`), and pend nothing.
    Retry,
}

/// Decides `rearm` from its first read of the backend's clock, the sticky
/// request flag and the earliest service time (`service::next`).
///
/// `waiter_due` gives the earliest deadline of a waiter not yet notified that
/// is after the reading (`wait::next`); it is called only on a successful read.
///
/// - `Ok(now)`: the rule as before. `due` is the earlier of `service_due` and
///   `waiter_due(now)`; the dispatch is pended if a request is recorded or
///   `due` is not after `now`.
/// - `Err(_)`: [`Rearm::Pend`] if a request is recorded, else [`Rearm::Retry`].
///   No deadline is used: without a reading, the filter that keeps an elapsed
///   waiter from re-triggering the alarm cannot be applied.
///
/// So while the clock keeps failing, `rearm` does not pend again by itself.
pub(crate) fn rearm(
    read: Result<Monotonic, ClockError>,
    requested: bool,
    service_due: u64,
    waiter_due: impl FnOnce(u64) -> u64,
) -> Rearm {
    match read {
        Ok(now) => {
            let due = service_due.min(waiter_due(now.0));
            Rearm::Arm {
                due,
                pend: requested || due <= now.0,
            }
        }
        Err(_) if requested => Rearm::Pend,
        Err(_) => Rearm::Retry,
    }
}

/// Whether `rearm` pends the dispatch again after arming `due`: `due` is a time
/// (not `u64::MAX`) and a second read gives a time at or after it.
///
/// `read` is called only when `due` is a time. If that read fails, the armed
/// time stands and nothing more is pended: the dispatch that the alarm fires
/// meets the failure.
pub(crate) fn passed_after_arm(
    due: u64,
    read: impl FnOnce() -> Result<Monotonic, ClockError>,
) -> bool {
    due != u64::MAX && read().is_ok_and(|now| due <= now.0)
}

/// What the dispatch records for one node after its cycle (`service::dispatch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Dispatched {
    /// The node's next service time; `u64::MAX` is no time (`service::next`
    /// treats it as nothing due).
    pub(crate) next: u64,
    /// Whether the dispatch stores the node's sticky request, which makes
    /// `rearm` pend the next dispatch whatever the clock reads.
    pub(crate) request: bool,
}

/// Decides what the dispatch records for a node from its cycle's plan.
///
/// - `Until(due)`: `due`, and no request, as before.
/// - `ServiceNow`: 0 and the sticky request, as before: the next dispatch is
///   pended at once.
/// - `ClockFailed { cause }`: the retry time of the cause's reading
///   (`WaitRequest::retry_at`, saturating), or `u64::MAX`, no time, when the
///   cause carries no reading; and no request.
///
/// So only a `ServiceNow` plan stores the request. A failing cycle gives
/// `ClockFailed`, never `ServiceNow`, so it stores none, and `rearm` after a
/// failed read of the backend's clock then pends nothing and arms only the
/// retry ([`rearm`]): a clock that keeps failing does not re-pend the dispatch
/// from its own cycles.
pub(crate) fn dispatched(plan: WaitRequest) -> Dispatched {
    match plan {
        WaitRequest::Until(due) => Dispatched {
            next: due,
            request: false,
        },
        WaitRequest::ServiceNow => Dispatched {
            next: 0,
            request: true,
        },
        WaitRequest::ClockFailed { cause } => Dispatched {
            next: WaitRequest::retry_at(WaitRequest::retry_from(cause)).map_or(u64::MAX, |at| at.0),
            request: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        deadline, dispatched, m7_ticks_to_ns, passed_after_arm, read, rearm, rv32_ticks_to_ns,
        unix_time_ms, wait_end, Deadline, Dispatched, Rearm,
    };
    use crate::platform::{ClockError, ClockFailure, Monotonic, WaitResult};
    use crate::transport::deadline_monitor::WaitRequest;
    use core::cell::Cell;

    // The bodies these functions replace, or sit beside, kept here as the
    // reference for "every successful read gives today's value".

    /// `Native::now`, which this change leaves as it is: 0 before boot, else
    /// the latch.
    fn latched_now(booted: bool, held_ns: &mut u64, device_ns: u64) -> u64 {
        if !booted {
            return 0;
        }
        *held_ns = (*held_ns).max(device_ns);
        *held_ns
    }
    /// `m7::now_ns` before this change.
    fn m7_saturating(ticks: u64) -> u64 {
        ticks.saturating_mul(40)
    }
    /// `rv32::now_ns` before this change (its fraction cannot overflow).
    fn rv32_saturating(t: u64) -> u64 {
        (t >> 15)
            .saturating_mul(1_000_000_000)
            .saturating_add(((t & 32767) * 1_000_000_000) >> 15)
    }
    /// `rearm` before this change, as (pend first, armed due, pend after).
    fn rearm_before(now: u64, requested: bool, due: u64, second: u64) -> (bool, u64, bool) {
        (
            requested || due <= now,
            due,
            due != u64::MAX && due <= second,
        )
    }

    #[test]
    fn before_boot_a_read_is_not_ready_and_reads_no_device() {
        let device_read = Cell::new(false);
        let result = read(false, 0, || {
            device_read.set(true);
            Some(5)
        });
        assert_eq!(result, Err(ClockError::NotReady));
        assert!(!device_read.get());
    }

    #[test]
    fn a_step_back_is_stepped_back_and_the_held_value_is_never_returned() {
        assert_eq!(
            read(true, 1_000, || Some(999)),
            Err(ClockError::SteppedBack)
        );
        assert_eq!(
            read(true, u64::MAX, || Some(0)),
            Err(ClockError::SteppedBack)
        );
        // The latch it replaces returned the held value here.
        let mut held = 1_000;
        assert_eq!(latched_now(true, &mut held, 999), 1_000);
    }

    #[test]
    fn a_conversion_overflow_is_out_of_range() {
        assert_eq!(read(true, 0, || None), Err(ClockError::OutOfRange));
        // An overflow is reported even when a held value exists.
        assert_eq!(read(true, 7, || None), Err(ClockError::OutOfRange));
    }

    #[test]
    fn a_good_read_gives_exactly_the_latched_value_of_before() {
        // Equal to the held value, above it, and at the largest reading.
        for (held, device) in [(0, 0), (0, 1), (500, 500), (500, 501), (40, u64::MAX)] {
            let mut latch = held;
            let before = latched_now(true, &mut latch, device);
            assert_eq!(read(true, held, || Some(device)), Ok(Monotonic(before)));
            // The caller raises its held value to the reading: the latch's new state.
            assert_eq!(device, latch);
        }
    }

    #[test]
    fn the_m7_conversion_is_checked_and_otherwise_unchanged() {
        let largest = u64::MAX / 40;
        for ticks in [0, 1, 25_000_000, largest] {
            assert_eq!(m7_ticks_to_ns(ticks), Some(m7_saturating(ticks)));
        }
        assert_eq!(m7_ticks_to_ns(largest + 1), None);
        assert_eq!(m7_ticks_to_ns(u64::MAX), None);
        // The saturating form, which now_ns keeps, is the checked one or u64::MAX.
        for ticks in [largest + 1, u64::MAX] {
            assert_eq!(
                m7_ticks_to_ns(ticks).unwrap_or(u64::MAX),
                m7_saturating(ticks)
            );
        }
    }

    #[test]
    fn the_rv32_conversion_is_checked_and_otherwise_unchanged() {
        // 18_446_744_073 whole seconds fit, and with them a fraction of at
        // most 23_250 ticks (709_533_691 ns of the 709_551_615 left).
        let largest_seconds = (u64::MAX / 1_000_000_000) << 15;
        let largest = largest_seconds | 23_250;
        let fits = [0, 1, 32_767, 32_768, 32_769, largest_seconds, largest];
        for ticks in fits {
            assert_eq!(rv32_ticks_to_ns(ticks), Some(rv32_saturating(ticks)));
        }
        assert_eq!(rv32_ticks_to_ns(32_768), Some(1_000_000_000));
        assert_eq!(rv32_ticks_to_ns(1), Some(30_517));
        assert_eq!(rv32_ticks_to_ns(largest), Some(18_446_744_073_709_533_691));
        for ticks in [largest + 1, largest_seconds + 32_768, u64::MAX] {
            assert_eq!(rv32_ticks_to_ns(ticks), None);
            assert_eq!(
                rv32_ticks_to_ns(ticks).unwrap_or(u64::MAX),
                rv32_saturating(ticks)
            );
        }
    }

    #[test]
    fn the_wall_clock_is_none_on_a_failed_read_and_unchanged_on_a_good_one() {
        for failure in [
            ClockError::NotReady,
            ClockError::SteppedBack,
            ClockError::OutOfRange,
        ] {
            assert_eq!(unix_time_ms(Err(failure), Some(1_000), 0), None);
        }
        // As before: base plus whole milliseconds since the boot reading.
        assert_eq!(
            unix_time_ms(Ok(Monotonic(3_999_999)), Some(1_000), 1_000_000),
            Some(1_002)
        );
        assert_eq!(unix_time_ms(Ok(Monotonic(5)), None, 0), None);
        assert_eq!(
            unix_time_ms(Ok(Monotonic(u64::MAX)), Some(u64::MAX), 0),
            None
        );
    }

    #[test]
    fn the_wait_reads_only_with_a_deadline_and_a_failed_read_ends_it() {
        let reads = Cell::new(0_u32);
        let count = |result: Result<Monotonic, ClockError>| {
            reads.set(reads.get() + 1);
            result
        };
        assert_eq!(
            deadline(None, || count(Err(ClockError::SteppedBack))),
            Deadline::Open
        );
        assert_eq!(reads.get(), 0);
        let d = Some(Monotonic(100));
        assert_eq!(deadline(d, || count(Ok(Monotonic(99)))), Deadline::Open);
        assert_eq!(deadline(d, || count(Ok(Monotonic(100)))), Deadline::Passed);
        assert_eq!(deadline(d, || count(Ok(Monotonic(101)))), Deadline::Passed);
        assert_eq!(
            deadline(d, || count(Err(ClockError::OutOfRange))),
            Deadline::ReadFailed
        );
        assert_eq!(reads.get(), 4);

        // A failed read ends the wait as Returned; a notification or a change
        // still wins over everything, and a passed deadline still times out.
        assert_eq!(
            wait_end(false, false, Deadline::ReadFailed),
            Some(WaitResult::Returned)
        );
        assert_eq!(wait_end(false, false, Deadline::Open), None);
        assert_eq!(
            wait_end(false, false, Deadline::Passed),
            Some(WaitResult::TimedOut)
        );
        for check in [Deadline::Open, Deadline::Passed, Deadline::ReadFailed] {
            assert_eq!(wait_end(true, false, check), Some(WaitResult::Returned));
            assert_eq!(wait_end(false, true, check), Some(WaitResult::Returned));
        }
    }

    #[test]
    fn repeated_failed_reads_with_no_request_never_pend_and_arm_the_retry() {
        let waiters_read = Cell::new(false);
        for failure in [
            ClockError::NotReady,
            ClockError::SteppedBack,
            ClockError::OutOfRange,
        ]
        .into_iter()
        .cycle()
        .take(30)
        {
            let plan = rearm(Err(failure), false, 0, |_| {
                waiters_read.set(true);
                0
            });
            assert_eq!(plan, Rearm::Retry);
        }
        // No deadline was consulted: a due service time of 0 did not pend.
        assert!(!waiters_read.get());
    }

    #[test]
    fn a_recorded_request_pends_once_per_failed_rearm_and_arms_nothing() {
        assert_eq!(
            rearm(Err(ClockError::SteppedBack), true, u64::MAX, |_| 0),
            Rearm::Pend
        );
        // The next rearm, after a dispatch cleared the request, does not pend.
        assert_eq!(
            rearm(Err(ClockError::SteppedBack), false, u64::MAX, |_| 0),
            Rearm::Retry
        );
    }

    #[test]
    fn a_good_read_keeps_the_rearm_decisions_of_before() {
        let cases = [
            // (now, requested, service_due, waiter_due, second read)
            (100, false, u64::MAX, u64::MAX, 101),
            (100, true, u64::MAX, u64::MAX, 101),
            (100, false, 150, u64::MAX, 120),
            (100, false, 150, 120, 121),
            (100, false, 90, u64::MAX, 101),
            (100, false, 100, u64::MAX, 100),
            (100, false, 150, 140, 150),
            (100, true, 150, 160, 149),
        ];
        for (now, requested, service_due, waiter, second) in cases {
            let seen = Cell::new(None);
            let plan = rearm(Ok(Monotonic(now)), requested, service_due, |at| {
                seen.set(Some(at));
                waiter
            });
            // wait::next is given the reading, as before.
            assert_eq!(seen.get(), Some(now));
            let due = service_due.min(waiter);
            let (pend_first, armed, pend_after) = rearm_before(now, requested, due, second);
            assert_eq!(
                plan,
                Rearm::Arm {
                    due: armed,
                    pend: pend_first
                }
            );
            assert_eq!(
                passed_after_arm(armed, || Ok(Monotonic(second))),
                pend_after
            );
        }
    }

    #[test]
    fn after_arming_a_failed_second_read_pends_nothing_and_a_disarm_reads_nothing() {
        assert!(!passed_after_arm(5, || Err(ClockError::SteppedBack)));
        let read_taken = Cell::new(false);
        let pended = passed_after_arm(u64::MAX, || {
            read_taken.set(true);
            Ok(Monotonic(u64::MAX))
        });
        assert!(!pended);
        assert!(!read_taken.get());
    }

    /// `service::dispatch`'s choice before this change, as (next, request).
    fn dispatched_before(due: Option<u64>) -> (u64, bool) {
        match due {
            Some(due) => (due, false),
            None => (0, true),
        }
    }

    const RETRY: u64 = WaitRequest::CLOCK_FAILED_RETRY_NS;

    #[test]
    fn the_dispatch_keeps_its_choices_for_until_and_service_now() {
        for due in [0, 1, 5_000, u64::MAX] {
            assert_eq!(
                dispatched(WaitRequest::Until(due)),
                Dispatched {
                    next: dispatched_before(Some(due)).0,
                    request: dispatched_before(Some(due)).1,
                }
            );
        }
        assert_eq!(
            dispatched(WaitRequest::ServiceNow),
            Dispatched {
                next: dispatched_before(None).0,
                request: dispatched_before(None).1,
            }
        );
    }

    #[test]
    fn a_failed_cycle_stores_no_request_and_is_due_at_the_retry_or_never() {
        for error in [
            ClockError::NotReady,
            ClockError::SteppedBack,
            ClockError::OutOfRange,
            ClockError::Os { code: -1 },
        ] {
            // No reading: no time.
            assert_eq!(
                dispatched(WaitRequest::ClockFailed {
                    cause: ClockFailure::Read(error)
                }),
                Dispatched {
                    next: u64::MAX,
                    request: false,
                }
            );
        }
        let stepped = |read: u64| WaitRequest::ClockFailed {
            cause: ClockFailure::SteppedBack {
                held: Monotonic(u64::MAX),
                read: Monotonic(read),
            },
        };
        // A reading: that reading plus the retry interval, saturating.
        for (read, next) in [
            (0, RETRY),
            (1_000, 1_000 + RETRY),
            (u64::MAX - RETRY, u64::MAX),
            (u64::MAX - 1, u64::MAX),
            (u64::MAX, u64::MAX),
        ] {
            assert_eq!(
                dispatched(stepped(read)),
                Dispatched {
                    next,
                    request: false,
                }
            );
        }
    }

    /// The text of `Native::try_now`'s body in `mcu.rs`, from the brace that
    /// opens it to the brace that closes it. `None` unless the file has
    /// exactly one `fn try_now(` and its braces balance.
    fn try_now_body(source: &'static str) -> Option<&'static str> {
        const SIGNATURE: &str = "fn try_now(";
        if source.matches(SIGNATURE).count() != 1 {
            return None;
        }
        let after = source.get(source.find(SIGNATURE)?..)?;
        let open = after.find('{')?;
        let mut depth = 0_usize;
        for (at, c) in after.char_indices().skip_while(|&(at, _)| at < open) {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return after.get(open..=at);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Pins source text, not behaviour. The MCU `Native::try_now` raises the
    /// held value that `read` compares with, by one assignment inside its
    /// `unsafe { BOOT.with(..) }` block; nothing else raises it on a good read.
    /// No host test can run that block (it reads the device and the boot
    /// cell), and it has run on no MCU or emulator, so this test reads
    /// `mcu.rs` instead: the assignment appears in `try_now`'s body exactly
    /// once, inside that block, after the successful-read decision
    /// (`decision::read(..)?`) and before the reading is returned. Deleting
    /// or moving the line fails it; it says nothing about what the line does.
    #[test]
    fn the_mcu_try_now_raises_the_held_value_once_after_a_successful_read() {
        const RAISE: &str = "s.max_ns = reading.0;";
        const DECISION: &str =
            "let reading = decision::read(s.resources.is_some(), s.max_ns, device::try_now_ns)?;";
        const BLOCK: &str = "BOOT.with(|s| {";
        const RETURN: &str = "Ok(reading)";
        let body = try_now_body(include_str!("../mcu.rs"));
        assert!(body.is_some(), "one try_now with balanced braces");
        let body = body.unwrap_or_default();
        for text in [RAISE, DECISION, BLOCK, RETURN] {
            assert_eq!(body.matches(text).count(), 1, "{text}");
        }
        // In this order: the unsafe block, the cell's closure, the decision,
        // the raise, the return of the reading.
        let at = ["unsafe {", BLOCK, DECISION, RAISE, RETURN].map(|text| body.find(text));
        assert!(at.iter().all(Option::is_some));
        assert!(at.iter().zip(at.iter().skip(1)).all(|(a, b)| a < b));
    }

    #[test]
    fn repeated_failing_cycles_with_no_recorded_request_never_pend_and_arm_only_the_retry() {
        let causes = [
            ClockFailure::Read(ClockError::NotReady),
            ClockFailure::SteppedBack {
                held: Monotonic(2_000),
                read: Monotonic(1_000),
            },
            ClockFailure::Read(ClockError::OutOfRange),
        ];
        // Each round is one dispatch of a node whose cycle failed, then the
        // rearm that ends it. The dispatch cleared the node's request before
        // the cycle, so the request `rearm` sees is the one the dispatch stored.
        for cause in causes.into_iter().cycle().take(30) {
            let node = dispatched(WaitRequest::ClockFailed { cause });
            assert!(!node.request);
            // The backend's own read fails too: no pend, only the retry.
            for error in [ClockError::NotReady, ClockError::SteppedBack] {
                assert_eq!(
                    rearm(Err(error), node.request, node.next, |_| u64::MAX),
                    Rearm::Retry
                );
            }
            // The backend's own read gives a time: nothing is pended before
            // the node's retry time, which is the armed time.
            assert_eq!(
                rearm(Ok(Monotonic(1_000)), node.request, node.next, |_| u64::MAX),
                Rearm::Arm {
                    due: node.next,
                    pend: false,
                }
            );
        }
        // The path this replaces for a failing cycle: a ServiceNow plan
        // stores the request, and rearm pends on every failed read.
        let node = dispatched(WaitRequest::ServiceNow);
        assert_eq!(
            rearm(Err(ClockError::SteppedBack), node.request, node.next, |_| 0),
            Rearm::Pend
        );
    }
}
