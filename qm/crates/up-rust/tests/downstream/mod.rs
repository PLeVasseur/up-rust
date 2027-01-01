// SPDX-License-Identifier: Apache-2.0
//! Pure-`up-rust` test transports written with public items only (zero external or binding deps):
//!
//! * [`network`]: an API-example network transport with Classic + Owned capabilities on one type.
//! * [`waiting_loan`]: a waiting zero-copy transport over [`ZeroCopyPool`](up_rust::ZeroCopyPool)
//!   with keyed waiter cleanup and deferred return servicing.
// Each test target uses a part of this module.
// A wrong count or index should stop the test.
#![allow(dead_code, clippy::arithmetic_side_effects)]

pub(crate) mod network;
pub(crate) mod waiting_loan;

use std::error::Error;
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use up_rust::{
    BoxFuture, EncodingId, UAttributes, UCode, UListener, UMessage, UStatus, UUID, UUri,
    WireDecoder, WireEncoder,
};

pub(crate) type TestResult = Result<(), Box<dyn Error>>;

pub(crate) const TOPIC: &str = "//vehicle-1/10AB/1/1/8001";
pub(crate) const RAW: EncodingId = EncodingId(7);

struct ThreadWake(Thread);

impl Wake for ThreadWake {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Private single-future executor so default-feature tests never depend on `test-util`.
#[expect(
    clippy::disallowed_methods,
    reason = "test-only single-future executor explicitly parks the calling thread"
)]
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWake(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}

#[expect(
    clippy::expect_used,
    reason = "test fixture helper fails loudly on poisoned mutex"
)]
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("test mutex not poisoned")
}

pub(crate) fn topic() -> Result<UUri, Box<dyn Error>> {
    static CACHED: std::sync::OnceLock<UUri> = std::sync::OnceLock::new();
    if let Some(uri) = CACHED.get() {
        return Ok(uri.clone());
    }
    let parsed: UUri = TOPIC.parse()?;
    let _ = CACHED.set(parsed.clone());
    Ok(parsed)
}

/// A fixed, distinct uProtocol UUID.
pub(crate) fn id(number: u64) -> UUID {
    UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0000 | number)
}

/// A Publish header that agrees with a payload of this presence.
pub(crate) fn header(number: u64, has_payload: bool) -> Result<UAttributes, Box<dyn Error>> {
    let header = UAttributes::publish(id(number), topic()?)?;
    Ok(if has_payload {
        header.with_encoding(RAW)
    } else {
        header
    })
}

pub(crate) fn message(number: u64, payload: Option<&[u8]>) -> Result<UMessage, Box<dyn Error>> {
    let header = header(number, payload.is_some())?;
    Ok(UMessage::from_parts(header, payload.map(<[u8]>::to_vec))?)
}

pub(crate) fn code<T>(result: Result<T, UStatus>) -> Option<UCode> {
    result.err().and_then(|status| status.canonical_code())
}

/// Polls once with a waker that does nothing.
pub(crate) fn poll_once<F: Future + ?Sized>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// Polls `future` `polls` times and then drops it. Returns the output if it finished earlier.
pub(crate) fn drop_after<T>(future: impl Future<Output = T>, polls: usize) -> Option<T> {
    let mut future = std::pin::pin!(future);
    for _ in 0..polls {
        if let Poll::Ready(output) = poll_once(future.as_mut()) {
            return Some(output);
        }
    }
    None
}

/// A future that is pending `0` more times. It wakes its task each time, so it also works in an
/// executor.
pub(crate) struct Yield(pub(crate) usize);

impl Future for Yield {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        match self.0.checked_sub(1) {
            Some(left) => {
                self.0 = left;
                context.waker().wake_by_ref();
                Poll::Pending
            }
            None => Poll::Ready(()),
        }
    }
}

/// Records what it receives, after `pauses` suspensions per message.
#[derive(Default)]
pub(crate) struct Recorder {
    pub(crate) pauses: usize,
    pub(crate) started: Mutex<Vec<UMessage>>,
    pub(crate) finished: Mutex<Vec<UMessage>>,
}

impl Recorder {
    pub(crate) fn pausing(pauses: usize) -> Self {
        Recorder {
            pauses,
            ..Recorder::default()
        }
    }

    pub(crate) fn finished(&self) -> Vec<UMessage> {
        lock(&self.finished).clone()
    }

    pub(crate) fn counts(&self) -> (usize, usize) {
        (lock(&self.started).len(), lock(&self.finished).len())
    }
}

impl UListener for Recorder {
    fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            lock(&self.started).push(message.clone());
            Yield(self.pauses).await;
            lock(&self.finished).push(message);
        })
    }
}

pub(crate) struct CountingWaker(pub(crate) std::sync::atomic::AtomicUsize);

impl Default for CountingWaker {
    fn default() -> Self {
        Self(std::sync::atomic::AtomicUsize::new(0))
    }
}

impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A listener/wait gate that suspends until another task or thread opens it.
#[derive(Default)]
pub(crate) struct Gate {
    pub(crate) polls: std::sync::atomic::AtomicUsize,
    pub(crate) is_open: std::sync::atomic::AtomicBool,
    pub(crate) inside: std::sync::atomic::AtomicUsize,
    pub(crate) done: std::sync::atomic::AtomicUsize,
    pub(crate) waker: Mutex<Option<Waker>>,
}

impl Gate {
    pub(crate) fn open(&self) {
        self.is_open
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(waker) = lock(&self.waker).take() {
            waker.wake();
        }
    }

    pub(crate) async fn wait(&self) {
        std::future::poll_fn(|cx| {
            self.polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let old = lock(&self.waker).replace(cx.waker().clone());
            drop(old);
            if self.is_open.load(std::sync::atomic::Ordering::SeqCst) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }
}

impl UListener for Gate {
    fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.inside
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.wait().await;
            self.done.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })
    }
}

/// Minimal test header codec covering Publish headers with optional encoding.
pub(crate) struct TestCodec;

impl WireEncoder<UAttributes> for TestCodec {
    fn encode(&self, header: &UAttributes, out: &mut Vec<u8>) -> Result<(), UStatus> {
        let src = header.source().to_string();
        let len = u8::try_from(src.len()).map_err(|_| UCode::InvalidArgument)?;
        let enc = header.encoding().map_or(0, |e| e.to_u32() + 1);
        out.extend_from_slice(&header.id().to_be_bytes());
        out.extend_from_slice(&enc.to_be_bytes());
        out.push(len);
        out.extend_from_slice(src.as_bytes());
        Ok(())
    }
}

impl WireDecoder<UAttributes> for TestCodec {
    fn decode(&self, bytes: &[u8]) -> Result<UAttributes, UStatus> {
        let (id_b, rest) = bytes.split_at_checked(16).ok_or(UCode::InvalidArgument)?;
        let (enc_b, rest) = rest.split_at_checked(4).ok_or(UCode::InvalidArgument)?;
        let (&len, src_b) = rest.split_first().ok_or(UCode::InvalidArgument)?;
        if src_b.len() != usize::from(len) {
            return Err(UCode::InvalidArgument.into());
        }
        let id = UUID::from_be_bytes(id_b.try_into().map_err(|_| UCode::InvalidArgument)?);
        let enc = u32::from_be_bytes(enc_b.try_into().map_err(|_| UCode::InvalidArgument)?);
        let hdr = UAttributes::publish(id, UUri::parse(src_b)?)?;
        Ok(match enc.checked_sub(1) {
            Some(n) => hdr.with_encoding(EncodingId::from_u32(n)?),
            None => hdr,
        })
    }
}

pub(crate) struct Clock(pub(crate) Mutex<Option<u64>>);
impl up_rust::platform::WallClock for Clock {
    fn now_ms(&self) -> Option<u64> {
        *lock(&self.0)
    }
}
impl Clock {
    pub(crate) fn at(t: u64) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Some(t))))
    }
    pub(crate) fn set(&self, now: Option<u64>) {
        *lock(&self.0) = now;
    }
}
