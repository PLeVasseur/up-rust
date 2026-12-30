// SPDX-License-Identifier: Apache-2.0
//! SeqLockCopy<3> Loom models: two-word `(epoch, version)` protocol, epoch wrap, and terminal exhaustion.
use crate::explore;
use loom::sync::Arc;
use loom::sync::atomic::{AtomicU32, Ordering::SeqCst};
use loom::thread;

const MAX_VALID_EVEN_VERSION: u32 = 0xFFFF_FFFC;

#[derive(Debug, PartialEq)]
enum Refusal {
    Invalid,
    Empty,
    Aborted,
    DataLoss,
    OutOfRange,
    Exhausted,
}
use Refusal::*;

struct Channel {
    epoch: AtomicU32,
    version: AtomicU32,
    length: AtomicU32,
    payload: [AtomicU32; 2],
}

impl Channel {
    fn new(epoch: u32, version: u32) -> Self {
        Self {
            epoch: AtomicU32::new(epoch),
            version: AtomicU32::new(version),
            length: AtomicU32::new(0),
            payload: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    fn publish(&self, bytes: &[u8]) -> Result<(), Refusal> {
        if bytes.len() > 8 {
            return Err(Invalid);
        }
        let epoch = self.epoch.load(SeqCst);
        let version = self.version.load(SeqCst);
        if version & 1 != 0 {
            return Err(Aborted);
        }
        if version > MAX_VALID_EVEN_VERSION || (epoch > 0 && version == 0) {
            return Err(DataLoss);
        }
        if epoch == u32::MAX && version == MAX_VALID_EVEN_VERSION {
            return Err(Exhausted);
        }
        self.version
            .compare_exchange(version, version.wrapping_add(1), SeqCst, SeqCst)
            .map_err(|_| Aborted)?;
        let next_version = if version == MAX_VALID_EVEN_VERSION {
            self.epoch.store(epoch.wrapping_add(1), SeqCst);
            2
        } else {
            version.wrapping_add(2)
        };
        self.length.store(bytes.len() as u32, SeqCst);
        let mut bytes = bytes.iter().copied();
        for word in &self.payload {
            let chunk = std::array::from_fn(|_| bytes.next().unwrap_or(0));
            word.store(u32::from_le_bytes(chunk), SeqCst);
        }
        self.version.store(next_version, SeqCst);
        Ok(())
    }

    fn snapshot_tracked(&self, out: &mut [u8], attempts: u32) -> (Result<usize, Refusal>, u32) {
        if attempts == 0 {
            out.fill(0);
            return (Err(Invalid), 0);
        }
        let max_bytes = 8;
        let mut refusal = Empty;
        let mut retries = 0u32;
        for attempt in 0..attempts {
            if attempt > 0 {
                retries += 1;
            }
            let e1 = self.epoch.load(SeqCst);
            let v1 = self.version.load(SeqCst);
            if e1 == 0 && v1 == 0 {
                continue;
            }
            refusal = Aborted;
            if (v1 & 1) != 0 || v1 == 0 || v1 > MAX_VALID_EVEN_VERSION {
                continue;
            }
            let len = self.length.load(SeqCst) as usize;
            if len <= max_bytes && len <= out.len() {
                let mut dest = out.iter_mut();
                for word in &self.payload {
                    for byte in word.load(SeqCst).to_le_bytes() {
                        if let Some(slot) = dest.next() {
                            *slot = byte;
                        }
                    }
                }
            }
            let v2 = self.version.load(SeqCst);
            let e2 = self.epoch.load(SeqCst);
            if v1 != v2 || e1 != e2 {
                continue;
            }
            if len > max_bytes {
                out.fill(0);
                return (Err(DataLoss), retries);
            }
            if len > out.len() {
                out.fill(0);
                return (Err(OutOfRange), retries);
            }
            out[len..].fill(0);
            return (Ok(len), retries);
        }
        out.fill(0);
        (Err(refusal), retries)
    }

    fn snapshot(&self, out: &mut [u8], attempts: u32) -> Result<usize, Refusal> {
        self.snapshot_tracked(out, attempts).0
    }
}

#[test]
fn racing_last_publication_never_tears() {
    explore(
        "snapshot_last_pub",
        &["old", "new", "refused and wiped"],
        || {
            let c = Arc::new(Channel::new(u32::MAX, MAX_VALID_EVEN_VERSION - 4));
            assert_eq!(c.publish(b"ABCDEFGH"), Ok(()));
            let reader = c.clone();
            let task = thread::spawn(move || {
                let mut out = [0xcc; 10];
                (reader.snapshot(&mut out, 1), out)
            });
            assert_eq!(c.publish(b"12345"), Ok(()));
            let (result, out) = task.join().unwrap();
            assert_eq!(c.epoch.load(SeqCst), u32::MAX);
            assert_eq!(c.version.load(SeqCst), MAX_VALID_EVEN_VERSION);
            assert_eq!(c.publish(b"refused"), Err(Exhausted));
            assert_eq!(c.epoch.load(SeqCst), u32::MAX);
            assert_eq!(c.version.load(SeqCst), MAX_VALID_EVEN_VERSION);
            let mut last = [0xcc; 10];
            assert_eq!(c.snapshot(&mut last, 1), Ok(5));
            assert_eq!(last, *b"12345\0\0\0\0\0");
            match result {
                Ok(8) if out == *b"ABCDEFGH\0\0" => 0,
                Ok(5) if out == last => 1,
                Err(Aborted) if out == [0; 10] => 2,
                _ => panic!("torn snapshot or dirty scratch {result:?} {out:?}"),
            }
        },
    );
}

#[test]
fn racing_epoch_wrap_multi_attempt_never_tears() {
    explore(
        "snapshot_epoch_wrap_multi",
        &[
            "attempt1_old",
            "attempt1_new",
            "attempt2_retry_succeeded",
            "aborted_and_wiped",
        ],
        || {
            let c = Arc::new(Channel::new(0, MAX_VALID_EVEN_VERSION - 2));
            assert_eq!(c.publish(b"OLD_WRAP"), Ok(()));
            let reader = c.clone();
            let task = thread::spawn(move || {
                let mut out = [0xaa; 10];
                let (res, retries) = reader.snapshot_tracked(&mut out, 2);
                (res, retries, out)
            });
            assert_eq!(c.publish(b"NEW11"), Ok(()));
            let (res, retries, out) = task.join().unwrap();
            assert_eq!(c.epoch.load(SeqCst), 1);
            assert_eq!(c.version.load(SeqCst), 2);
            match (res, retries) {
                (Ok(8), 0) if out == *b"OLD_WRAP\0\0" => 0,
                (Ok(5), 0) if out == *b"NEW11\0\0\0\0\0" => 1,
                (Ok(5), 1) if out == *b"NEW11\0\0\0\0\0" => 2,
                (Err(Aborted), 1) if out == [0; 10] => 3,
                bad => panic!("torn or unexpected epoch-wrap multi-attempt outcome: {bad:?}"),
            }
        },
    );
}
