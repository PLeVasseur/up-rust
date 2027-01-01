// SPDX-License-Identifier: Apache-2.0
//! One handle for every capability of one transport, with capability-aware dispatch.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use up_core::status::UCode;

use super::classic::{ExposureWitness, SendFuture, UTransport};
use super::error::{CommitError, Exposure};
use super::owned::UOwnedTransport;
use super::spi::{CounterU64, issue_nonzero_u64};
use super::zero_copy::UZeroCopyByteTransport;
use crate::message::UMessage;
use crate::status::UStatus;

/// Monotonic allocator for process-unique transport IDs issued via [`TransportId::try_issue`].
static NEXT_TRANSPORT_ID: CounterU64 = CounterU64::new(1);

/// Stable logical identity of a transport instance.
///
/// Integrators that construct `TransportId(n)` manually are responsible for keeping IDs distinct
/// across distinct transport instances; [`TransportHandle`] relies on `TransportId` equality to bind
/// capabilities to one instance, so colliding manual IDs are indistinguishable. Use
/// [`TransportId::try_issue`] for monotonic process-unique IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransportId(pub u64);

impl TransportId {
    /// Issues a fresh non-zero transport ID without wrapping.
    ///
    /// # Errors
    ///
    /// `RESOURCE_EXHAUSTED` once the `u64` identity space is exhausted.
    pub fn try_issue() -> Result<Self, UStatus> {
        issue_nonzero_u64(&NEXT_TRANSPORT_ID).map(TransportId)
    }
}

// Address equality alone also matches an adapter's offset-zero inner field.
// Dispatch through a blanket implementation, including for borrowed adapters.
// This corroborates the address check, without relying on vtable deduplication.
#[doc(hidden)]
pub trait PortKind {
    fn concrete_port(&self) -> &'static str;
}
impl<T> PortKind for T {
    fn concrete_port(&self) -> &'static str {
        std::any::type_name::<T>()
    }
}

/// Names the transport instance behind a capability.
///
/// The three capabilities are separate traits, and one transport can offer several of them. They
/// share this trait, so [`TransportHandle`] can check that they belong to one instance.
pub trait TransportIdentity: Send + Sync + PortKind {
    /// The identity, which is the same for every capability of one transport.
    fn transport_id(&self) -> TransportId;
}

/// One of the three sibling transport capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    /// [`UTransport`]: complete owned messages.
    Classic,
    /// [`UOwnedTransport`]: reserve, then a synchronous commit.
    Owned,
    /// [`UZeroCopyByteTransport`]: loaned slots.
    ZeroCopy,
}

impl Capability {
    /// `"classic"`, `"owned"` or `"zero-copy"`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Capability::Classic => "classic",
            Capability::Owned => "owned",
            Capability::ZeroCopy => "zero-copy",
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The capabilities that one transport offers, under one identity.
///
/// It registers capabilities and looks them up. Only a classic capability can send a bare message:
/// owned and zero-copy frames need a prepared route, so they are sent through their own traits.
///
/// ```
/// use std::sync::Arc;
/// use up_rust::transport::spi::{ReservationPort, ReservationTicket};
/// use up_rust::{
///     BoxFuture, Capability, CommitError, CommitReceipt, ListenerGuard, OwnedFrame,
///     OwnedReservation, OwnedSendError, RouteHandle, SendFuture, TransportHandle, TransportId,
///     TransportIdentity, UCode, UListener, UMessage, UOwnedTransport, UStatus, UTransport, UUri,
/// };
///
/// struct StubTransport(TransportId);
/// impl TransportIdentity for StubTransport {
///     fn transport_id(&self) -> TransportId { self.0 }
/// }
/// impl UTransport for StubTransport {
///     fn send(&self, _msg: UMessage) -> SendFuture<'_> {
///         SendFuture::from_ready(Ok(()))
///     }
///     fn send_owned(self: Arc<Self>, _msg: UMessage) -> SendFuture<'static> {
///         SendFuture::from_ready(Ok(()))
///     }
///     fn register_listener<'a>(
///         &'a self,
///         _source: &'a UUri,
///         _sink: Option<&'a UUri>,
///         _listener: Arc<dyn UListener>,
///     ) -> BoxFuture<'a, Result<ListenerGuard, UStatus>> {
///         Box::pin(async { Err(UCode::Unimplemented.into()) })
///     }
/// }
/// impl ReservationPort for StubTransport {
///     fn commit_reserved(
///         &self,
///         _ticket: ReservationTicket,
///         frame: OwnedFrame,
///     ) -> Result<CommitReceipt<'_>, OwnedSendError> {
///         Err(OwnedSendError::not_exposed(UCode::Unimplemented.into(), frame))
///     }
///     fn commit_reserved_owned(
///         self: Arc<Self>,
///         _ticket: ReservationTicket,
///         frame: OwnedFrame,
///     ) -> Result<CommitReceipt<'static>, OwnedSendError> {
///         Err(OwnedSendError::not_exposed(UCode::Unimplemented.into(), frame))
///     }
///     fn abort_reserved(&self, _ticket: ReservationTicket) {}
/// }
/// impl UOwnedTransport for StubTransport {
///     fn reserve_owned(
///         &self,
///         _route: RouteHandle,
///         _len: Option<usize>,
///     ) -> BoxFuture<'_, Result<OwnedReservation<'_>, UStatus>> {
///         Box::pin(async { Err(UCode::Unimplemented.into()) })
///     }
///     fn receive_owned(&self, _route: RouteHandle) -> BoxFuture<'_, Result<OwnedFrame, UStatus>> {
///         Box::pin(async { Err(UCode::Unimplemented.into()) })
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let local = Arc::new(StubTransport(TransportId(1)));
/// let handle = TransportHandle::new(TransportId(1))
///     .with_classic(local.clone())?
///     .with_owned(local)?;
/// assert_eq!(handle.capabilities(), [Capability::Classic, Capability::Owned]);
/// assert!(handle.zero_copy().is_none());
///
/// // A capability of another transport is refused.
/// let other = Arc::new(StubTransport(TransportId(2)));
/// let refused = handle.with_classic(other);
/// assert_eq!(refused.err().and_then(|s| s.canonical_code()), Some(UCode::InvalidArgument));
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
#[must_use]
pub struct TransportHandle {
    id: TransportId,
    classic: Option<Arc<dyn UTransport>>,
    owned: Option<Arc<dyn UOwnedTransport>>,
    zero_copy: Option<Arc<dyn UZeroCopyByteTransport>>,
}

fn admit(expected: TransportId, actual: TransportId, present: bool) -> Result<(), UStatus> {
    if expected != actual {
        Err(UStatus::fail(
            UCode::InvalidArgument,
            format!(
                "transport id {} does not match handle id {}",
                actual.0, expected.0
            ),
        ))
    } else if present {
        Err(UStatus::fail(
            UCode::AlreadyExists,
            "capability already registered",
        ))
    } else {
        Ok(())
    }
}

impl TransportHandle {
    /// A handle with no capabilities yet.
    pub fn new(id: TransportId) -> Self {
        TransportHandle {
            id,
            classic: None,
            owned: None,
            zero_copy: None,
        }
    }

    /// Registers the classic capability.
    ///
    /// # Errors
    ///
    /// `INVALID_ARGUMENT` for another transport's ID, `ALREADY_EXISTS` when already registered.
    pub fn with_classic(mut self, transport: Arc<dyn UTransport>) -> Result<Self, UStatus> {
        admit(self.id, transport.transport_id(), self.classic.is_some())?;
        self.classic = Some(transport);
        Ok(self)
    }

    /// Registers the owned capability.
    ///
    /// # Errors
    ///
    /// `INVALID_ARGUMENT` for another transport's ID, `ALREADY_EXISTS` when already registered.
    pub fn with_owned(mut self, transport: Arc<dyn UOwnedTransport>) -> Result<Self, UStatus> {
        admit(self.id, transport.transport_id(), self.owned.is_some())?;
        self.owned = Some(transport);
        Ok(self)
    }

    /// Registers the zero-copy capability.
    ///
    /// # Errors
    ///
    /// `INVALID_ARGUMENT` for another transport's ID, `ALREADY_EXISTS` when already registered.
    pub fn with_zero_copy(
        mut self,
        transport: Arc<dyn UZeroCopyByteTransport>,
    ) -> Result<Self, UStatus> {
        admit(self.id, transport.transport_id(), self.zero_copy.is_some())?;
        self.zero_copy = Some(transport);
        Ok(self)
    }

    /// The identity.
    #[must_use]
    pub fn id(&self) -> TransportId {
        self.id
    }

    /// The registered capabilities, in the order classic, owned, zero-copy.
    #[must_use]
    pub fn capabilities(&self) -> Vec<Capability> {
        [
            (self.classic.is_some(), Capability::Classic),
            (self.owned.is_some(), Capability::Owned),
            (self.zero_copy.is_some(), Capability::ZeroCopy),
        ]
        .into_iter()
        .filter_map(|(present, capability)| present.then_some(capability))
        .collect()
    }

    /// The classic capability, if registered.
    #[must_use]
    pub fn classic(&self) -> Option<&Arc<dyn UTransport>> {
        self.classic.as_ref()
    }

    /// The owned capability, if registered.
    #[must_use]
    pub fn owned(&self) -> Option<&Arc<dyn UOwnedTransport>> {
        self.owned.as_ref()
    }

    /// The zero-copy capability, if registered.
    #[must_use]
    pub fn zero_copy(&self) -> Option<&Arc<dyn UZeroCopyByteTransport>> {
        self.zero_copy.as_ref()
    }

    /// Starts a lazy, independently owned Classic send with the real issuer witness.
    pub fn send_owned(&self, message: UMessage) -> HandleSendFuture<'static> {
        HandleSendFuture(match &self.classic {
            Some(port) => port.clone().send_owned(message),
            None => {
                SendFuture::from_ready(Err(CommitError::not_exposed(UCode::Unimplemented.into())))
            }
        })
    }
    /// Wait for an owned reservation that keeps its issuing adapter alive.
    #[must_use = "the request must be polled to run"]
    pub fn reserve_owned_static(
        &self,
        route: crate::RouteHandle,
        len: Option<usize>,
    ) -> super::BoxFuture<'static, Result<super::OwnedReservation<'static>, UStatus>> {
        let owner = self.owned.clone();
        Box::pin(async move {
            let port = owner.ok_or(UCode::Unimplemented)?;
            let grant = port
                .reserve_owned(route, len)
                .await
                .map_err(UStatus::for_refusal)?;
            grant.share(port.clone()).map_err(UStatus::for_refusal)
        })
    }
    /// Reserve a write slot without borrowing the handle or header.
    #[must_use = "the request must be polled to run"]
    pub fn reserve_loan_owned(
        &self,
        route: crate::RouteHandle,
        attributes: crate::UAttributes,
        len: Option<usize>,
    ) -> super::BoxFuture<'static, Result<super::WriteLoan<'static>, UStatus>> {
        let owner = self.zero_copy.clone();
        Box::pin(async move {
            let port = owner.ok_or(UCode::Unimplemented)?;
            let request = super::LoanRequest::new(route, &attributes, len)?;
            let grant = port
                .reserve_loan(request)
                .await
                .map_err(UStatus::for_refusal)?;
            grant.share(port.clone()).map_err(UStatus::for_refusal)
        })
    }
    /// Receive a read loan that owns the actual issuer.
    #[must_use = "the request must be polled to run"]
    pub fn receive_loan_owned(
        &self,
        route: crate::RouteHandle,
    ) -> super::BoxFuture<'static, Result<super::ReadLoan<'static>, UStatus>> {
        let owner = self.zero_copy.clone();
        Box::pin(async move {
            let port = owner.ok_or(UCode::Unimplemented)?;
            let grant = port
                .receive_loan(route)
                .await
                .map_err(UStatus::for_refusal)?;
            grant.share(port.clone()).map_err(UStatus::for_refusal)
        })
    }

    /// Sends a message through the classic capability, and returns that capability.
    ///
    /// # Errors
    ///
    /// `UNIMPLEMENTED` (`NotExposed`) without a classic capability, otherwise the transport's
    /// [`CommitError`] preserving [`Exposure`].
    pub fn send(&self, message: UMessage) -> HandleSendFuture<'_> {
        let send = match &self.classic {
            Some(classic) => classic.send(message),
            None => SendFuture::from_ready(Err(CommitError::not_exposed(UStatus::fail(
                UCode::Unimplemented,
                "no classic capability to send a message with",
            )))),
        };
        HandleSendFuture(send)
    }
}

/// A handle dispatch retaining the underlying transport's cancellation witness.
#[derive(Debug)]
#[must_use = "poll or await the send"]
pub struct HandleSendFuture<'a>(SendFuture<'a>);

impl HandleSendFuture<'_> {
    /// The transport's current exposure snapshot.
    pub fn exposure(&self) -> Exposure {
        self.0.exposure()
    }

    /// Retain this witness to read after dropping the handle send.
    pub fn witness(&self) -> ExposureWitness {
        self.0.witness()
    }

    /// Cancel the underlying transport operation and then sample exposure.
    pub fn cancel(self) -> Exposure {
        self.0.cancel()
    }
}

impl Future for HandleSendFuture<'_> {
    type Output = Result<Capability, CommitError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0)
            .poll(cx)
            .map(|result| result.map(|()| Capability::Classic))
    }
}

impl fmt::Debug for TransportHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportHandle")
            .field("id", &self.id)
            .field("capabilities", &self.capabilities())
            .finish()
    }
}
