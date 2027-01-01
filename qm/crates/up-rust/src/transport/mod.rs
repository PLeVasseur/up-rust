// SPDX-License-Identifier: Apache-2.0
//! Three flat sibling transport capabilities and the handle that bundles them.
//!
//! | Capability | Trait | Send | Receive |
//! |---|---|---|---|
//! | Classic | [`UTransport`] | [`send`](UTransport::send) | [`receive`](UTransport::receive), [`register_listener`](UTransport::register_listener) |
//! | Owned | [`UOwnedTransport`] | [`reserve_owned`](UOwnedTransport::reserve_owned), then [`commit`](OwnedReservation::commit) | [`receive_owned`](UOwnedTransport::receive_owned) |
//! | Zero-copy | [`UZeroCopyByteTransport`] | [`reserve_loan`](UZeroCopyByteTransport::reserve_loan), [`fill`](WriteLoan::fill), then [`commit`](FilledLoan::commit) | [`receive_loan`](UZeroCopyByteTransport::receive_loan) |
//!
//! No capability extends another. All three name their transport through [`TransportIdentity`], and
//! their verbs differ, so one type can implement several and still be called with plain method syntax.
//! Each trait is `dyn`-compatible: async methods use [`BoxFuture`] or [`SendFuture`], without a macro or a
//! runtime dependency.
//!
//! # Cancellation
//!
//! These rules hold for every implementation:
//!
//! * **An unpolled request has no effect.** A lost `select` branch that was never polled sends,
//!   reserves and dequeues nothing.
//! * **The step that moves custody is synchronous**: commit, abort, return, adopt and
//!   [`try_reserve_loan`](UZeroCopyByteTransport::try_reserve_loan) are not `async`, so a cancelled
//!   task never stops in the middle of one. Both owned and loan commit transfer custody.
//!   Await the [`CommitReceipt`] for final completion. Pending receipts can already be in flight.
//! * **Dropping a pending `reserve_*` or `receive_*` future changes nothing.** It keeps no credit, and
//!   the frame that it waited for stays queued.
//! * **Dropping a guard gives up what it holds.** A reservation or an unpublished loan is aborted and
//!   a read loan is returned (or recorded as a serviceable return debt via
//!   [`LoanPort::defer_return_slot`](spi::LoanPort::defer_return_slot) for a retryable refusal).
//!   The adapter quarantines ambiguous physical releases and consumes the token.
//!   `mem::forget` leaks the slot.
//!
//! [`UTransport`] states what a dropped `send` and a dropped [`ListenerGuard::unregister`] leave behind.
//!
//! ```
//! use std::sync::Arc;
//! use up_rust::{UOwnedTransport, UTransport, UZeroCopyByteTransport};
//!
//! // All three are object safe.
//! fn store(
//!     _classic: Arc<dyn UTransport>,
//!     _owned: Arc<dyn UOwnedTransport>,
//!     _zero_copy: Arc<dyn UZeroCopyByteTransport>,
//! ) {
//! }
//! ```

#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod classic;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod error;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod filter;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod handle;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod owned;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod route;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
pub mod spi;
#[cfg_attr(
    not(test),
    forbid(clippy::disallowed_methods, clippy::disallowed_types)
)]
mod zero_copy;

use std::future::Future;
use std::pin::Pin;

pub use classic::{ExposureWitness, ListenerId, SendFuture, UListener, UTransport};
pub use error::{
    CommitError, Exposure, FillCause, FillError, ForwardError, LoanAdoptError, LoanReturnError,
    OwnedFrameError, OwnedSendError, PayloadConversionError, RouteForwardError,
};
pub use filter::{LocalAuthority, LocalAuthorityError, MessageFilter, MessageFilterError};
pub use handle::{Capability, HandleSendFuture, TransportHandle, TransportId, TransportIdentity};
pub use owned::{
    ByteChunk, CommitReceipt, OwnedFrame, OwnedPayload, OwnedReservation, OwnedSendFailure,
    OwnedSendFuture, OwnedSendWitness, StableByteOwner, UOwnedTransport, UOwnedTransportExt,
};
pub use route::{OwnedBudget, OwnedRouteConfig, OwnedRouteError};
pub use spi::{ListenerGuard, UninitWriteCursor};
pub use zero_copy::{
    FilledLoan, ForwardPath, LoanRequest, ReadLoan, RxLoanPoll, ServiceReport,
    UZeroCopyByteTransport, WriteLoan, ZeroCopyDomain, forward_loan, forward_loan_into,
    forward_route,
};

/// A boxed, `Send` future: used directly or inside [`SendFuture`].
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub(crate) enum PortRef<'a, T: ?Sized> {
    Borrowed(&'a T),
    Shared(std::sync::Arc<T>),
}
impl<T: ?Sized> std::ops::Deref for PortRef<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        match self {
            Self::Borrowed(port) => port,
            Self::Shared(port) => port,
        }
    }
}
