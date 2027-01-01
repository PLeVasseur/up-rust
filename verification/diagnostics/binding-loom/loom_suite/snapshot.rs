// SPDX-License-Identifier: Apache-2.0
//! Exhaustive Loom models for real `up_binding_core::platform::SeqLockCopy`.

use crate::{ABORTED, EXHAUSTED, explore};
use loom::thread;
use up_binding_core::platform::{SeqLockCopy, StaticOnce};

const LOOM_MAX_EPOCH: u32 = 1;
const LOOM_MAX_VALID_EVEN_VERSION: u32 = 4;

#[test]
fn racing_last_publication_never_tears() {
    explore(
        "snapshot_3barrier_cas_last_pub",
        &["old", "new", "refused and wiped"],
        || {
            loom::lazy_static! {
                static ref CH: StaticOnce<SeqLockCopy<3>> = StaticOnce::new(SeqLockCopy::new());
            }
            let (mut writer, reader) = CH.try_take().unwrap().split();
            assert_eq!(writer.try_publish(b"P1"), Ok(()));
            assert_eq!(writer.try_publish(b"P2"), Ok(()));
            assert_eq!(writer.try_publish(b"ABCDEFGH"), Ok(()));
            let task = thread::spawn(move || {
                let mut out = [0xcc; 10];
                (reader.try_snapshot(&mut out, 1), out)
            });
            assert_eq!(writer.try_publish(b"12345"), Ok(()));
            let (result, out) = task.join().unwrap();
            assert_eq!(writer.try_publish(b"refused"), Err(EXHAUSTED));
            let mut last = [0xcc; 10];
            let mut stamp = None;
            assert_eq!(
                reader.try_snapshot_if_newer(&mut stamp, &mut last, 1),
                Ok(Some(5))
            );
            let stamp = stamp.expect("published stamp");
            assert_eq!(
                (stamp.epoch(), stamp.version()),
                (LOOM_MAX_EPOCH, LOOM_MAX_VALID_EVEN_VERSION)
            );
            assert_eq!(last, *b"12345\0\0\0\0\0");
            match result {
                Ok(8) if out == *b"ABCDEFGH\0\0" => 0,
                Ok(5) if out == last => 1,
                Err(code) if code == ABORTED && out == [0; 10] => 2,
                _ => panic!("torn snapshot or dirty scratch {result:?} {out:?}"),
            }
        },
    );
}

#[test]
fn racing_nocas_publication_never_tears() {
    explore(
        "snapshot_3barrier_nocas_sram",
        &["old", "new", "refused and wiped"],
        || {
            loom::lazy_static! {
                static ref CH: StaticOnce<SeqLockCopy<3>> = StaticOnce::new(SeqLockCopy::new());
            }
            let (mut writer, reader) = CH.try_take().unwrap().split();
            assert_eq!(writer.try_publish_single_writer_nocas(b"ABCDEFGH"), Ok(()));
            let task = thread::spawn(move || {
                let mut out = [0xcc; 10];
                (reader.try_snapshot(&mut out, 1), out)
            });
            assert_eq!(writer.try_publish_single_writer_nocas(b"123"), Ok(()));
            let (result, out) = task.join().unwrap();
            match result {
                Ok(8) if out == *b"ABCDEFGH\0\0" => 0,
                Ok(3) if out == *b"123\0\0\0\0\0\0\0" => 1,
                Err(code) if code == ABORTED && out == [0; 10] => 2,
                _ => panic!("torn non-CAS snapshot or dirty scratch {result:?} {out:?}"),
            }
        },
    );
}

#[test]
fn racing_epoch_wrap_multi_attempt_never_tears() {
    explore(
        "snapshot_3barrier_epoch_wrap_multi",
        &["old_before_wrap", "new_after_wrap", "aborted_and_wiped"],
        || {
            loom::lazy_static! {
                static ref CH: StaticOnce<SeqLockCopy<3>> = StaticOnce::new(SeqLockCopy::new());
            }
            let (mut writer, reader) = CH.try_take().unwrap().split();
            assert_eq!(writer.try_publish_single_writer_nocas(b"P1"), Ok(()));
            assert_eq!(writer.try_publish_single_writer_nocas(b"OLD_WRAP"), Ok(()));
            let task = thread::spawn(move || {
                let mut out = [0xaa; 10];
                let res = reader.try_snapshot(&mut out, 2);
                (res, out)
            });
            assert_eq!(writer.try_publish_single_writer_nocas(b"NEW11"), Ok(()));
            let (res, out) = task.join().unwrap();
            let mut stamp = None;
            let mut post = [0u8; 10];
            assert_eq!(
                reader.try_snapshot_if_newer(&mut stamp, &mut post, 1),
                Ok(Some(5))
            );
            let stamp = stamp.expect("wrapped stamp");
            assert_eq!((stamp.epoch(), stamp.version()), (1, 2));
            match res {
                Ok(8) if out == *b"OLD_WRAP\0\0" => 0,
                Ok(5) if out == *b"NEW11\0\0\0\0\0" => 1,
                Err(code) if code == ABORTED && out == [0; 10] => 2,
                bad => panic!("torn or unexpected epoch-wrap multi-attempt outcome: {bad:?}"),
            }
        },
    );
}

#[test]
fn racing_snapshot_if_newer_fast_skips_or_updates_coherently() {
    explore(
        "snapshot_if_newer_stamp",
        &["unchanged_skip", "updated_new", "aborted_wiped"],
        || {
            loom::lazy_static! {
                static ref CH: StaticOnce<SeqLockCopy<3>> = StaticOnce::new(SeqLockCopy::new());
            }
            let (mut writer, reader) = CH.try_take().unwrap().split();
            assert_eq!(writer.try_publish_single_writer_nocas(b"INIT"), Ok(()));
            let mut stamp = None;
            let mut initial = [0u8; 8];
            assert_eq!(
                reader.try_snapshot_if_newer(&mut stamp, &mut initial, 1),
                Ok(Some(4))
            );
            assert_eq!(&initial[..4], b"INIT");

            let task = thread::spawn(move || {
                let mut buf = *b"INIT\0\0\0\0";
                let mut st = stamp;
                let res = reader.try_snapshot_if_newer(&mut st, &mut buf, 1);
                (res, st, buf)
            });
            assert_eq!(writer.try_publish_single_writer_nocas(b"FRESH99"), Ok(()));
            let (res, st, buf) = task.join().unwrap();
            match res {
                Ok(None) if buf == *b"INIT\0\0\0\0" && st == stamp => 0,
                Ok(Some(7)) if buf == *b"FRESH99\0" && st != stamp => 1,
                Err(code) if code == ABORTED && buf == [0; 8] && st == stamp => 2,
                bad => panic!("unexpected if_newer outcome: {bad:?}"),
            }
        },
    );
}

#[test]
fn racing_epoch_rollover_same_version_never_tears() {
    explore(
        "snapshot_rollover_aba",
        &["old", "mid", "new", "aborted"],
        || {
            loom::lazy_static! {
                static ref CH: StaticOnce<SeqLockCopy<3>> = StaticOnce::new(SeqLockCopy::new());
            }
            let (mut writer, reader) = CH.try_take().unwrap().split();
            assert_eq!(writer.try_publish_single_writer_nocas(b"AAAAAAAA"), Ok(()));
            let task = thread::spawn(move || {
                let mut out = [0xcc; 10];
                (reader.try_snapshot(&mut out, 1), out)
            });
            assert_eq!(writer.try_publish_single_writer_nocas(b"MID_WRAP"), Ok(()));
            assert_eq!(writer.try_publish_single_writer_nocas(b"BBBBBBBB"), Ok(()));
            let (res, out) = task.join().unwrap();
            let mut stamp = None;
            let mut post = [0u8; 10];
            assert_eq!(
                reader.try_snapshot_if_newer(&mut stamp, &mut post, 1),
                Ok(Some(8))
            );
            let stamp = stamp.expect("rolled-over stamp");
            assert_eq!((stamp.epoch(), stamp.version()), (1, 2));
            match res {
                Ok(8) if out == *b"AAAAAAAA\0\0" => 0,
                Ok(8) if out == *b"MID_WRAP\0\0" => 1,
                Ok(8) if out == *b"BBBBBBBB\0\0" => 2,
                Err(code) if code == ABORTED && out == [0; 10] => 3,
                bad => panic!("torn snapshot across epoch rollover: {bad:?} {out:?}"),
            }
        },
    );
}
