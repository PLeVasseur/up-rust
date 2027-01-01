// SPDX-License-Identifier: Apache-2.0
//! The classic capability: complete owned messages.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use up_core::{UCode, UUri};

use super::BoxFuture;
use super::error::{CommitError, Exposure};
use super::handle::TransportIdentity;
use super::spi::{CounterU64, issue_nonzero_u64};
use crate::message::UMessage;
use crate::status::UStatus;

/// Monotonic allocator for process-unique listener IDs issued via [`ListenerId::try_issue`].
static NEXT_LISTENER_ID: CounterU64 = CounterU64::new(1);

/// A read-only observation of transport handoff, retained even after cancellation.
/// Read this after dropping the send so the transport has finished cancelling it.
#[derive(Clone, Debug)]
#[must_use]
pub struct ExposureWitness(Arc<AtomicBool>);

impl ExposureWitness {
    /// Whether handoff may have occurred.
    pub fn exposure(&self) -> Exposure {
        if self.0.load(Ordering::Acquire) {
            Exposure::Uncertain
        } else {
            Exposure::NotExposed
        }
    }
}

/// Boxed Classic send future with an atomic pre/post-exposure witness readable on drop.
///
/// Before bytes cross the transport's linearization boundary (for example, before socket write
/// handoff), [`SendFuture::exposure`] returns [`Exposure::NotExposed`]. Once the transport has
/// handed bytes to the wire or local delivery queue, it flips the witness and
/// [`SendFuture::exposure`] returns [`Exposure::Uncertain`].
#[must_use = "futures do nothing unless polled or awaited"]
pub struct SendFuture<'a> {
    inner: Option<BoxFuture<'a, Result<(), CommitError>>>,
    result: Result<(), CommitError>,
    exposed: Arc<AtomicBool>,
}

impl<'a> SendFuture<'a> {
    /// Wraps `inner` with a transport-owned atomic exposure witness.
    ///
    /// Publish `true` with release ordering at handoff. A background issuer must
    /// serialize cancellation with handoff so dropping an unissued operation
    /// cancels it. A snapshot alone cannot stop a concurrent issuer.
    pub fn new(inner: BoxFuture<'a, Result<(), CommitError>>, exposed: Arc<AtomicBool>) -> Self {
        SendFuture {
            inner: Some(inner),
            result: Ok(()),
            exposed,
        }
    }

    /// Wraps a future that cannot expose a frame while pending, such as a local refusal.
    pub fn not_exposed(inner: BoxFuture<'a, Result<(), CommitError>>) -> Self {
        SendFuture {
            inner: Some(inner),
            result: Ok(()),
            exposed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// A send future that resolves immediately with `result`.
    pub fn from_ready(result: Result<(), CommitError>) -> Self {
        let already = !matches!(&result, Err(e) if e.exposure() == Exposure::NotExposed);
        SendFuture {
            inner: None,
            result,
            exposed: Arc::new(AtomicBool::new(already)),
        }
    }

    /// A snapshot. Use [`Self::cancel`] for the result after cancellation.
    pub fn exposure(&self) -> Exposure {
        self.witness().exposure()
    }

    /// Keeps a read-only witness alive across drop, including external cancellation.
    pub fn witness(&self) -> ExposureWitness {
        ExposureWitness(self.exposed.clone())
    }

    /// Cancels the operation before sampling the final handoff witness.
    pub fn cancel(self) -> Exposure {
        let witness = self.witness();
        drop(self);
        witness.exposure()
    }
}

impl Future for SendFuture<'_> {
    type Output = Result<(), CommitError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(inner) = &mut self.inner {
            let mut result = std::task::ready!(inner.as_mut().poll(cx));
            // Drop may finish a serialized handoff. Observe the final witness before
            // permitting any retry, even if the adapter returned a contradictory refusal.
            self.inner = None;
            if let Err(error) = &mut result
                && self.exposed.load(Ordering::Acquire)
            {
                error.mark_uncertain();
            }
            if !matches!(&result, Err(e) if e.exposure() == Exposure::NotExposed) {
                self.exposed.store(true, Ordering::Release);
            }
            self.result = result;
        }
        Poll::Ready(self.result.clone())
    }
}

impl fmt::Debug for SendFuture<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SendFuture")
            .field("exposure", &self.exposure())
            .finish_non_exhaustive()
    }
}

/// Receives the messages that a transport pushes.
pub trait UListener: Send + Sync {
    /// Handles one message. A transport runs the callbacks of one registration one at a time.
    fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()>;

    /// Optional non-blocking synchronous handoff fast path.
    ///
    /// Listeners that only push into a bounded channel or mailbox (such as `up-streamer` ingress
    /// bridges) may override this to accept `message` with zero `BoxFuture` allocations. Returning
    /// `Err(message)` asks the transport to fall back to [`Self::on_receive`].
    ///
    /// # Errors
    ///
    /// Returns the unchanged `message` when asynchronous handling via [`Self::on_receive`] is
    /// required.
    fn try_on_receive(&self, message: UMessage) -> Result<(), UMessage> {
        Err(message)
    }
}

/// Diagnostic name of one registration, issued by its endpoint.
/// ```compile_fail,E0603
/// let fake = up_rust::ListenerId(42);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ListenerId(pub(crate) u64);

impl ListenerId {
    /// Issues a fresh non-zero listener ID without wrapping.
    ///
    /// # Errors
    ///
    /// `RESOURCE_EXHAUSTED` once the `u64` identity space is exhausted.
    pub fn try_issue() -> Result<Self, UStatus> {
        issue_nonzero_u64(&NEXT_LISTENER_ID).map(ListenerId)
    }

    /// Returns the underlying monotonic identifier value.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// The classic transport capability: complete owned [`UMessage`] values.
///
/// It suits network transports that carry complete uProtocol messages such as Zenoh, MQTT 5,
/// and CloudEvents. Service-oriented SOME/IP bindings map uProtocol fields onto SOME/IP
/// RPC/event payloads outside the full-envelope Classic `UTransport` model.
///
/// # Filters
///
/// A pair of addresses selects messages, as [`MessageFilter`](super::MessageFilter) defines. An
/// implementation should use that type, so that every transport matches alike.
///
/// # A dropped `send`
///
/// `send` accepts a message in one synchronous step. Dropped before that step, it has sent nothing.
/// Dropped after it, the message is still delivered: once to each registration that matched and stays
/// registered, or, on a network, as far as the network takes it. A message never reaches only some of
/// the registrations because its sender went away.
///
/// Retain the returned guard for the subscription lifetime. Dropping or calling
/// [`super::ListenerGuard::revoke`] closes admission; awaiting
/// [`super::ListenerGuard::unregister`] unregisters asynchronously.
pub trait UTransport: TransportIdentity {
    /// Sends one message, preserving [`Exposure`] on both refusal and drop/cancellation.
    ///
    /// Called from inside a listener callback, it completes once the message is accepted, because
    /// waiting for delivery could mean waiting for that callback.
    fn send(&self, message: UMessage) -> SendFuture<'_>;
    /// Own the sender until cancellation or completion.
    fn send_owned(self: Arc<Self>, message: UMessage) -> SendFuture<'static>;

    /// Pulls the oldest queued message that the filter accepts. It does not wait: `NOT_FOUND` means
    /// that none is queued. Messages that the filter does not accept stay queued.
    ///
    /// A transport that only pushes keeps this default, which refuses with `UNIMPLEMENTED`.
    fn receive<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
    ) -> BoxFuture<'a, Result<UMessage, UStatus>> {
        let _ = (source, sink);
        Box::pin(async {
            Err(UStatus::fail(
                UCode::Unimplemented,
                "this transport does not support pull",
            ))
        })
    }

    /// Registers `listener` for the messages that the filter accepts.
    ///
    /// Registering an equivalent resolved filter and the same `Arc` again returns another
    /// guard with the same [`ListenerId`], and each message is still delivered to it once. Refusals are
    /// `INVALID_ARGUMENT` for a filter that is not valid, `OUT_OF_RANGE` for one that the transport
    /// cannot express, and `RESOURCE_EXHAUSTED`.
    fn register_listener<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
        listener: Arc<dyn UListener>,
    ) -> BoxFuture<'a, Result<super::ListenerGuard, UStatus>>;
}
