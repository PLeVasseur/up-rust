// SPDX-License-Identifier: Apache-2.0
//! The zero-copy byte capability: loaned slots behind RAII guards.

use super::PortRef;
use super::spi::ByteSink;
use std::cell::Cell;
use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use up_core::attributes::UAttributesValidationError;
use up_core::{FrameMeta, RouteHandle, UCode, UStatusCode, WireFormatId};

use super::error::{
    CommitError, Exposure, FillCause, FillError, ForwardError, LoanAdoptError, LoanReturnError,
    RouteForwardError,
};
use super::handle::TransportIdentity;
use super::spi::{CounterU64, FillRefused, LoanPort, LoanToken, TokenRefused, issue_nonzero_u64};
use super::{BoxFuture, CommitReceipt};
use crate::attributes::UAttributes;
use crate::status::UStatus;

/// Outcome of one bounded transport maintenance pass ([`UZeroCopyByteTransport::service`]).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[must_use]
pub struct ServiceReport {
    /// Deferred maintenance items completed during this call.
    pub completed: u32,
    /// Items that faulted and could not be reclaimed during this call.
    pub faulted: u32,
    /// Whether additional pending maintenance work remains for a subsequent call.
    pub more_work: bool,
}

/// The next domain. `0` is the exhaustion sentinel after issuing `u64::MAX`.
static NEXT_DOMAIN: CounterU64 = CounterU64::new(1);

/// A shared-memory domain. A loan can move without a copy only between transports of one domain.
///
/// Whoever owns the memory issues one domain for it, and each transport over the same memory reports
/// that value. Two owners never have the same domain, because nobody chooses the number:
///
/// ```
/// use up_rust::ZeroCopyDomain;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// assert_ne!(ZeroCopyDomain::try_issue()?, ZeroCopyDomain::try_issue()?);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ZeroCopyDomain(u64);

impl ZeroCopyDomain {
    /// A new domain, unlike any other in this process, without wrapping.
    ///
    /// # Errors
    ///
    /// `RESOURCE_EXHAUSTED` once the process-wide `u64` domain space is exhausted.
    pub fn try_issue() -> Result<Self, UStatus> {
        issue_nonzero_u64(&NEXT_DOMAIN).map(ZeroCopyDomain)
    }
}

/// What a transmit loan is for: a route, the header and the payload length.
///
/// The header is part of the request because a shared-memory transport writes it into the slot first,
/// and only then knows where the payload starts. It cannot change afterwards.
///
/// ```
/// use up_rust::{EncodingId, LoanRequest, RouteHandle, UAttributes};
///
/// # fn request(route: RouteHandle) -> Result<(), Box<dyn std::error::Error>> {
/// let header = UAttributes::publish(up_rust::UUID::from_words(0x0190_e4c3_1a2b_7000,0x8000_0000_0000_0001), "/10AB/1/1/8001".parse()?)?;
/// // `None` is an absent payload and `Some(0)` an empty one. The header has to agree.
/// assert!(LoanRequest::new(route, &header, None).is_ok());
/// assert!(LoanRequest::new(route, &header, Some(0)).is_err());
/// let header = header.with_encoding(EncodingId(1));
/// assert!(LoanRequest::new(route, &header, Some(0)).is_ok());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub struct LoanRequest<'r> {
    route: RouteHandle,
    attributes: &'r UAttributes,
    payload_len: Option<usize>,
}

impl<'r> LoanRequest<'r> {
    /// A request for a slot on `route`.
    ///
    /// # Errors
    ///
    /// The first rule that the header breaks, including the agreement of encoding and payload. No
    /// transport ever sees such a request, so it costs no slot.
    pub fn new(
        route: RouteHandle,
        attributes: &'r UAttributes,
        payload_len: Option<usize>,
    ) -> Result<Self, UAttributesValidationError> {
        attributes.validate(payload_len.is_some())?;
        Ok(LoanRequest {
            route,
            attributes,
            payload_len,
        })
    }

    /// The route.
    pub fn route(&self) -> RouteHandle {
        self.route
    }

    /// The header.
    #[must_use = "borrows the header"]
    pub fn attributes(&self) -> &'r UAttributes {
        self.attributes
    }

    /// The payload length in bytes, or `None` for an absent payload.
    #[must_use]
    pub fn payload_len(&self) -> Option<usize> {
        self.payload_len
    }

    /// The request as frame metadata, for a transport over synchronous
    /// [`Tx`](up_core::Tx) and [`Rx`](up_core::Rx) traits.
    ///
    /// # Errors
    ///
    /// As [`FrameMeta::for_len`].
    pub fn to_frame_meta<const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        &self,
        format: WireFormatId,
    ) -> Result<FrameMeta<TOKEN_CAP, TRACE_CAP>, UStatusCode> {
        FrameMeta::for_len(
            &self.attributes.as_attributes_ref(),
            self.payload_len,
            format,
        )
    }
}

/// A transmit slot that nobody has published. Dropping it aborts it.
struct Slot<'a> {
    transport: PortRef<'a, dyn UZeroCopyByteTransport + 'a>,
    token: Option<LoanToken>,
}

impl PartialEq for Slot<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.transport.transport_id() == other.transport.transport_id() && self.token == other.token
    }
}

impl Eq for Slot<'_> {}

impl fmt::Debug for Slot<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.transport.transport_id())
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            self.transport.abort_slot(token);
        }
    }
}

/// A guard without its token. The guards take the token only when they are consumed, so this does not
/// happen; it is a refusal instead of a panic.
fn no_token() -> UStatus {
    UStatus::fail(UCode::Internal, "the loan has no token")
}

/// Immutable header metadata carried by a reserved [`WriteLoan`].
#[derive(Debug, PartialEq, Eq)]
struct WriteLoanHeader {
    attributes: UAttributes,
    payload_len: Option<usize>,
}

/// A transmit slot that is loaned but not written.
///
/// It has no `commit`: only a successful [`fill`](WriteLoan::fill) gives a [`FilledLoan`], so a slot
/// that is unwritten or partly written cannot be published.
///
/// ```compile_fail,E0599
/// fn publish_unwritten(loan: up_rust::WriteLoan<'_>) {
///     let _ = loan.commit(); // error: no method named `commit`
/// }
/// ```
///
/// ```compile_fail,E0599
/// fn duplicate(loan: up_rust::WriteLoan<'_>) {
///     let _ = loan.clone(); // error: `WriteLoan` is not `Clone`
/// }
/// ```
///
/// Dropping the loan aborts it, also when a `fill` closure panics.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "dropping a write loan aborts it"]
pub struct WriteLoan<'a> {
    slot: Slot<'a>,
    header: Box<WriteLoanHeader>,
    /// A refused fill may have left bytes behind.
    tainted: bool,
    _not_sync: PhantomData<Cell<()>>,
}

/// Runs the caller's closure on the reserved bytes. On success only the written front is not zero; on
/// failure nothing is.
fn write_slot<E>(
    slot: &mut [u8],
    reserved: usize,
    fill: impl FnOnce(&mut [u8]) -> Result<usize, E>,
) -> Result<usize, FillCause<E>> {
    if slot.len() != reserved {
        return Err(FillCause::Transport(UStatus::fail(
            UCode::Internal,
            "the transport lent a slot of another length",
        )));
    }
    let cause = match fill(slot) {
        Ok(written) => match slot.get_mut(written..) {
            Some(rest) => {
                zeroize::Zeroize::zeroize(rest);
                return Ok(written);
            }
            None => FillCause::TooLong {
                offered: written,
                reserved,
            },
        },
        Err(error) => FillCause::Writer(error),
    };
    zeroize::Zeroize::zeroize(slot);
    Err(cause)
}

impl<'a> WriteLoan<'a> {
    pub(crate) fn share(
        mut self,
        owner: Arc<dyn UZeroCopyByteTransport>,
    ) -> Result<WriteLoan<'static>, UStatus> {
        if !std::ptr::addr_eq(&*self.slot.transport, Arc::as_ptr(&owner))
            || (*self.slot.transport).concrete_port() != (*owner).concrete_port()
        {
            return Err(UCode::FailedPrecondition.into());
        }
        Ok(WriteLoan {
            header: self.header,
            tainted: self.tainted,
            slot: Slot {
                transport: PortRef::Shared(owner),
                token: self.slot.token.take(),
            },
            _not_sync: PhantomData,
        })
    }
    pub(super) fn new(
        transport: &'a dyn UZeroCopyByteTransport,
        token: LoanToken,
        attributes: UAttributes,
        payload_len: Option<usize>,
    ) -> Self {
        WriteLoan {
            slot: Slot {
                transport: PortRef::Borrowed(transport),
                token: Some(token),
            },
            header: Box::new(WriteLoanHeader {
                attributes,
                payload_len,
            }),
            tainted: false,
            _not_sync: PhantomData,
        }
    }

    /// The immutable header that this slot was reserved for.
    #[must_use = "borrows the reserved header"]
    pub fn attributes(&self) -> &UAttributes {
        &self.header.attributes
    }

    /// The reserved payload length, or `None` when the loan was reserved without a payload.
    #[must_use]
    pub fn payload_len(&self) -> Option<usize> {
        self.header.payload_len
    }

    /// Writes the payload in place. `fill` sees exactly the reserved bytes, all zero, and returns how
    /// many of them it used, counted from the front. The rest is cleared and not published.
    ///
    /// ```
    /// use std::convert::Infallible;
    /// use up_rust::{FilledLoan, FillError, WriteLoan};
    ///
    /// fn write<'a>(loan: WriteLoan<'a>) -> Result<FilledLoan<'a>, FillError<'a, Infallible>> {
    ///     loan.fill(|slot| {
    ///         let used = slot.len().min(2);
    ///         slot.iter_mut().take(used).for_each(|byte| *byte = 0xFF);
    ///         Ok(used)
    ///     })
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`FillError`], with the loan. If the writer closure failed or returned an oversize length, the
    /// slot is wiped before returning; if `fill_slot` itself refused or did not invoke the closure,
    /// the loan is marked tainted so any subsequent [`fill`](Self::fill) zeroes the lent slice before
    /// running the next closure.
    pub fn fill<E>(
        self,
        fill: impl FnOnce(&mut [u8]) -> Result<usize, E>,
    ) -> Result<FilledLoan<'a>, FillError<'a, E>> {
        let Some(reserved) = self.header.payload_len else {
            return Err(FillError::new(FillCause::NoPayload, self));
        };
        let Some(token) = &self.slot.token else {
            return Err(FillError::new(FillCause::Transport(no_token()), self));
        };
        let tainted = self.tainted;
        let mut fill = Some(fill);
        let mut outcome = None;
        let lent = self.slot.transport.fill_slot(token, &mut |slot| {
            if let Some(fill) = fill.take() {
                if tainted {
                    zeroize::Zeroize::zeroize(slot);
                }
                outcome = Some(write_slot(slot, reserved, fill));
            } else {
                zeroize::Zeroize::zeroize(slot);
                outcome = Some(Err(FillCause::Transport(UCode::Internal.into())));
            }
        });
        let cause = match (lent, outcome) {
            (Ok(()), Some(Ok(written))) => {
                return Ok(FilledLoan {
                    slot: self.slot,
                    written: Some(written),
                    _not_sync: PhantomData,
                });
            }
            (_, Some(Err(cause))) => cause,
            (Err(FillRefused::WriteOnce), _) => FillCause::WriteOnce,
            (Err(FillRefused::Status(status)), _) => FillCause::Transport(status.for_refusal()),
            (Ok(()), None) => FillCause::Transport(UStatus::fail(
                UCode::Internal,
                "the transport did not lend the slot",
            )),
        };
        let mut loan = self;
        loan.tainted = true;
        Err(FillError::new(cause, loan))
    }

    /// Initializes a payload by appending bytes without a pre-zero pass.
    /// The cursor counts initialized bytes, including explicit padding.
    /// It clears the unused tail on success and wipes the region on a writer
    /// error, overflow or unwind. A backend refusal preserves the live loan.
    ///
    /// # Errors
    ///
    /// [`FillError`] holds the loan. Unsupported ports return `UNIMPLEMENTED`
    /// before invoking the writer. An ignored cursor overflow still fails.
    pub fn fill_uninit<E>(
        self,
        fill: impl FnOnce(&mut dyn ByteSink) -> Result<(), E>,
    ) -> Result<FilledLoan<'a>, FillError<'a, E>> {
        let Some(reserved) = self.header.payload_len else {
            return Err(FillError::new(FillCause::NoPayload, self));
        };
        let Some(token) = &self.slot.token else {
            return Err(FillError::new(FillCause::Transport(no_token()), self));
        };
        let inconsistent = || {
            FillCause::Transport(UStatus::fail(
                UCode::Internal,
                "inconsistent uninitialized loan fill",
            ))
        };
        let mut fill = Some(fill);
        let mut outcome = None;
        let lent = self.slot.transport.fill_slot_uninit(token, &mut |cursor| {
            let Some(writer) = fill.take() else {
                outcome = Some(Err(inconsistent()));
                return false;
            };
            if cursor.filled_len() != 0 || cursor.remaining() != reserved {
                outcome = Some(Err(inconsistent()));
                return false;
            }
            let result = writer(cursor);
            let result = if let Some(offered) = cursor.overrun() {
                Err(FillCause::TooLong { offered, reserved })
            } else {
                result
                    .map(|()| cursor.filled_len())
                    .map_err(FillCause::Writer)
            };
            let success = result.as_ref().is_ok_and(|&written| written <= reserved);
            outcome = Some(result);
            success
        });
        let cause = match (lent, outcome) {
            (Ok(reported), Some(Ok(written))) if reported == written && written <= reserved => {
                return Ok(FilledLoan {
                    slot: self.slot,
                    written: Some(written),
                    _not_sync: PhantomData,
                });
            }
            (_, Some(Err(cause))) => cause,
            (Err(FillRefused::WriteOnce), _) => FillCause::WriteOnce,
            (Err(FillRefused::Status(status)), Some(_))
                if status.canonical_code() == Some(UCode::Unimplemented) =>
            {
                inconsistent()
            }
            (Err(FillRefused::Status(status)), _) => FillCause::Transport(status.for_refusal()),
            (Ok(_), _) => inconsistent(),
        };
        let mut loan = self;
        loan.tainted |= fill.is_none();
        Err(FillError::new(cause, loan))
    }

    /// Copies `bytes` into the slot. They may be shorter than the reservation.
    ///
    /// Uses [`fill_uninit`](Self::fill_uninit) when supported by the transport to avoid an
    /// unnecessary full-buffer pre-zeroing pass, falling back to [`fill`](Self::fill) otherwise.
    ///
    /// # Errors
    ///
    /// As [`WriteLoan::fill`], with [`FillCause::TooLong`] for more bytes than are reserved.
    pub fn write_all(self, bytes: &[u8]) -> Result<FilledLoan<'a>, FillError<'a, Infallible>> {
        match self.fill_uninit(|cursor| {
            // Overflow is latched and translated to FillCause::TooLong by fill_uninit.
            let _ = cursor.put_slice(bytes);
            Ok(())
        }) {
            Ok(filled) => Ok(filled),
            Err(err)
                if matches!(
                    err.cause(),
                    FillCause::Transport(status) if status.canonical_code() == Some(UCode::Unimplemented)
                ) =>
            {
                err.into_loan().fill(|slot| {
                    if let Some(front) = slot.get_mut(..bytes.len()) {
                        front.copy_from_slice(bytes);
                    }
                    // A length beyond the slot is refused by `fill`.
                    Ok(bytes.len())
                })
            }
            Err(err) => Err(err),
        }
    }

    /// Completes a loan that was reserved without a payload.
    ///
    /// # Errors
    ///
    /// [`FillCause::PayloadExpected`], with the loan, when a payload was reserved, even an empty one.
    pub fn without_payload(self) -> Result<FilledLoan<'a>, FillError<'a, Infallible>> {
        match self.header.payload_len {
            None => Ok(FilledLoan {
                slot: self.slot,
                written: None,
                _not_sync: PhantomData,
            }),
            Some(reserved) => Err(FillError::new(
                FillCause::PayloadExpected { reserved },
                self,
            )),
        }
    }

    /// Gives the slot up.
    pub fn abort(self) {}
}

/// A transmit slot that is ready to be published. Dropping it aborts it.
///
/// ```compile_fail,E0599
/// fn duplicate(loan: up_rust::FilledLoan<'_>) {
///     let _ = loan.clone(); // error: `FilledLoan` is not `Clone`
/// }
/// ```
#[derive(Debug, PartialEq, Eq)]
#[must_use = "dropping a filled loan aborts it"]
pub struct FilledLoan<'a> {
    slot: Slot<'a>,
    written: Option<usize>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<'a> FilledLoan<'a> {
    /// The payload length that a commit publishes, or `None` for an absent payload.
    #[must_use]
    pub fn payload_len(&self) -> Option<usize> {
        self.written
    }

    /// Consumes the slot on every outcome. Await the returned receipt to observe
    /// delivery or failure. Keep its witness if another operation may cancel it.
    ///
    /// # Errors
    ///
    /// The transport's refusal, and whether a receiver may have seen the frame.
    pub fn commit(mut self) -> Result<CommitReceipt<'a>, CommitError> {
        match self.slot.token.take() {
            Some(token) => match &self.slot.transport {
                PortRef::Borrowed(port) => port.commit_slot(token, self.written),
                PortRef::Shared(port) => port.clone().commit_slot_owned(token, self.written),
            },
            None => Err(CommitError::not_exposed(no_token())),
        }
    }

    /// Gives the slot up.
    pub fn abort(self) {}
}

/// A received slot. Dropping it offers the slot to `return_slot` once and records a serviceable
/// return debt via `defer_return_slot` only for a confirmed live token.
///
/// The payload can be read only inside [`ReadLoan::with_payload`], so no reference to it outlives the
/// loan. A loan is move-only and cannot be returned twice:
///
/// ```compile_fail,E0599
/// fn duplicate(loan: up_rust::ReadLoan<'_>) {
///     let _ = loan.clone(); // error: `ReadLoan` is not `Clone`
/// }
/// ```
///
/// ```compile_fail,E0382
/// fn twice(loan: up_rust::ReadLoan<'_>) {
///     let _ = loan.return_loan();
///     let _ = loan.return_loan(); // error[E0382]: use of moved value
/// }
/// ```
///
/// ```compile_fail,E0521
/// fn escape<'a>(loan: &'a up_rust::ReadLoan<'a>) -> Option<&'a [u8]> {
///     let mut escaped = None;
///     let _ = loan.with_payload(|payload| {
///         escaped = payload;
///     });
///     escaped // error[E0521]: borrowed data escapes outside of closure
/// }
/// ```
#[must_use = "dropping a read loan returns it"]
pub struct ReadLoan<'a> {
    transport: PortRef<'a, dyn UZeroCopyByteTransport + 'a>,
    token: Option<LoanToken>,
    attributes: UAttributes,
    payload_len: Option<usize>,
    _not_sync: PhantomData<Cell<()>>,
}

impl PartialEq for ReadLoan<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.transport.transport_id() == other.transport.transport_id()
            && self.token == other.token
            && self.attributes == other.attributes
            && self.payload_len == other.payload_len
    }
}

impl Eq for ReadLoan<'_> {}

impl<'a> ReadLoan<'a> {
    pub(super) fn share(
        mut self,
        owner: Arc<dyn UZeroCopyByteTransport>,
    ) -> Result<ReadLoan<'static>, UStatus> {
        if !std::ptr::addr_eq(&*self.transport, Arc::as_ptr(&owner))
            || (*self.transport).concrete_port() != (*owner).concrete_port()
        {
            return Err(UCode::FailedPrecondition.into());
        }
        let attributes = self.attributes.clone();
        Ok(ReadLoan {
            attributes,
            payload_len: self.payload_len,
            transport: PortRef::Shared(owner),
            token: self.token.take(),
            _not_sync: PhantomData,
        })
    }
    pub(super) fn new(
        transport: &'a dyn UZeroCopyByteTransport,
        token: LoanToken,
        attributes: UAttributes,
        payload_len: Option<usize>,
    ) -> Self {
        ReadLoan {
            transport: PortRef::Borrowed(transport),
            token: Some(token),
            attributes,
            payload_len,
            _not_sync: PhantomData,
        }
    }

    /// The header.
    #[must_use = "borrows the header"]
    pub fn attributes(&self) -> &UAttributes {
        &self.attributes
    }

    /// Whether the frame has a payload, even an empty one.
    #[must_use]
    pub fn has_payload(&self) -> bool {
        self.payload_len.is_some()
    }

    /// The payload length in bytes, or `None` for an absent payload.
    #[must_use]
    pub fn payload_len(&self) -> Option<usize> {
        self.payload_len
    }

    /// The domain of the lending transport.
    #[must_use]
    pub fn domain(&self) -> ZeroCopyDomain {
        self.transport.domain()
    }

    /// Runs `visit` on the payload, in place: `None` for an absent payload and `Some(&[])` for an empty
    /// one. The result cannot borrow the payload. Nested calls (and synchronized cross-thread calls,
    /// since `ReadLoan` is `Send + !Sync`) see the whole payload.
    ///
    /// # Errors
    ///
    /// The transport's refusal. `visit` has then not run.
    pub fn with_payload<R>(&self, visit: impl FnOnce(Option<&[u8]>) -> R) -> Result<R, UStatus> {
        let token = self.token.as_ref().ok_or_else(no_token)?;
        let mut visit = Some(visit);
        let mut result = None;
        self.transport
            .read_slot(token, &mut |payload| {
                // A payload that is not the announced one is a defect of the transport.
                if payload.map(<[u8]>::len) == self.payload_len
                    && let Some(visit) = visit.take()
                {
                    result = Some(visit(payload));
                }
            })
            .map_err(UStatus::for_refusal)?;
        result.ok_or_else(|| {
            UStatus::fail(
                UCode::Internal,
                "the transport did not show the announced payload",
            )
        })
    }

    /// Returns the loan.
    ///
    /// # Errors
    ///
    /// [`LoanReturnError`], with any retained loan. Dropping a live loan offers it once more
    /// and records debt on retryable refusal. Quarantined releases are never retried.
    pub fn return_loan(mut self) -> Result<(), LoanReturnError<'a>> {
        let Some(token) = self.token.take() else {
            return Err(LoanReturnError::new(no_token(), self));
        };
        match self.transport.return_slot(token) {
            Ok(()) => Ok(()),
            Err(TokenRefused { status, token }) => {
                let Some(token) = token else {
                    return Err(LoanReturnError::spent(status));
                };
                self.token = Some(token);
                Err(LoanReturnError::new(status, self))
            }
        }
    }

    /// Moves the loan to `route` of `target`, whose receivers then see the frame. It needs no copy, so
    /// both transports have to share one domain.
    ///
    /// # Errors
    ///
    /// [`LoanAdoptError`], with any retained loan. Cross-domain adoption returns
    /// `FAILED_PRECONDITION`. Lost custody (`into_loan()` is `None`) represents
    /// uncertain publication and masks [`LoanAdoptError::status`] and
    /// [`LoanAdoptError::abandon`] to non-retryable `UNKNOWN`.
    pub fn try_adopt(
        mut self,
        target: &dyn UZeroCopyByteTransport,
        route: RouteHandle,
    ) -> Result<(), LoanAdoptError<'a>> {
        let domain = self.domain();
        if domain != target.domain() {
            let status = UStatus::fail(UCode::FailedPrecondition, "different zero-copy domains");
            return Err(LoanAdoptError::new(status, self));
        }
        let Some(token) = self.token.take() else {
            return Err(LoanAdoptError::new(no_token(), self));
        };
        match target.adopt_slot(domain, token, route) {
            Ok(()) => Ok(()),
            Err(TokenRefused { status, token }) => {
                let Some(token) = token else {
                    return Err(LoanAdoptError::spent(status));
                };
                self.token = Some(token);
                Err(LoanAdoptError::new(status, self))
            }
        }
    }
}

impl Drop for ReadLoan<'_> {
    fn drop(&mut self) {
        if let Some(token) = self.token.take()
            && let Err(TokenRefused {
                token: Some(token), ..
            }) = self.transport.return_slot(token)
        {
            self.transport.defer_return_slot(token);
        }
    }
}

impl fmt::Debug for ReadLoan<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadLoan")
            .field("transport", &self.transport.transport_id())
            .field("attributes", &self.attributes)
            .field("payload_len", &self.payload_len)
            .finish()
    }
}

/// How [`forward_loan`], [`forward_loan_into`] or [`forward_route`] moved a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardPath {
    /// Both transports share a domain: the slot changed hands and nothing was copied.
    Adopted,
    /// The payload was copied once, into a slot of the target.
    Copied,
}

impl ForwardPath {
    /// The logical number of payload copies selected by this path (`0` for adopted, `1` for copied).
    #[must_use]
    pub fn copies(self) -> u32 {
        match self {
            ForwardPath::Adopted => 0,
            ForwardPath::Copied => 1,
        }
    }
}

/// Release source credit before awaiting destination completion.
async fn forward_received<'a>(
    loan: ReadLoan<'a>,
    target: &dyn UZeroCopyByteTransport,
    route: RouteHandle,
) -> Result<ForwardPath, ForwardError<'a>> {
    if loan.domain() == target.domain() {
        return match loan.try_adopt(target, route) {
            Ok(()) => Ok(ForwardPath::Adopted),
            Err(refused) => {
                let raw_status = refused.raw_status_for_diagnostics().clone();
                Err(match refused.into_loan() {
                    Some(loan) => ForwardError::holding(raw_status, loan),
                    None => ForwardError::after_return(CommitError::refused(
                        raw_status,
                        Exposure::Uncertain,
                    )),
                })
            }
        };
    }
    let request = match LoanRequest::new(route, loan.attributes(), loan.payload_len()) {
        Ok(request) => request,
        Err(error) => return Err(ForwardError::holding(error.into(), loan)),
    };
    let slot = match target.try_reserve_loan(request) {
        Ok(slot) => slot,
        Err(status) => return Err(ForwardError::holding(status, loan)),
    };
    forward_loan_into(loan, slot).await
}

/// On first poll, copies a received `loan` into a pre-reserved `target_slot`, returns the source loan
/// before committing, then awaits the destination receipt.
///
/// Callers that want to wait for target capacity without holding a source loan reserve `target_slot`
/// first via [`UZeroCopyByteTransport::reserve_loan`], then call `forward_loan_into`.
///
/// # Errors
///
/// [`ForwardError`] retains the loan until the source token is consumed.
/// A failed return aborts the destination, including on an ambiguous release.
pub async fn forward_loan_into<'a>(
    loan: ReadLoan<'a>,
    target_slot: WriteLoan<'_>,
) -> Result<ForwardPath, ForwardError<'a>> {
    if loan.attributes() != target_slot.attributes()
        || loan.payload_len() != target_slot.payload_len()
    {
        target_slot.abort();
        return Err(ForwardError::holding(
            UStatus::fail(
                UCode::InvalidArgument,
                "target write loan header or payload length does not match source read loan",
            ),
            loan,
        ));
    }
    let copied = match loan.with_payload(|payload| match payload {
        Some(bytes) => target_slot.write_all(bytes),
        None => target_slot.without_payload(),
    }) {
        Ok(Ok(filled)) => filled,
        Ok(Err(refused)) => {
            let status = refused.abandon().into_status();
            return Err(ForwardError::holding(status, loan));
        }
        Err(status) => return Err(ForwardError::holding(status, loan)),
    };
    if let Err(refused) = loan.return_loan() {
        copied.abort();
        let status = refused.status().clone();
        return Err(match refused.into_loan() {
            Some(loan) => ForwardError::holding(status, loan),
            None => ForwardError::after_return(CommitError::not_exposed(status)),
        });
    }
    copied
        .commit()
        .map_err(ForwardError::after_return)?
        .await
        .map_err(ForwardError::after_return)?;
    Ok(ForwardPath::Copied)
}

/// Publishes an already-received frame on `route` of `target`, header and payload.
///
/// Within one domain the loan is adopted. Across domains, forwarding reserves target capacity
/// synchronously via [`UZeroCopyByteTransport::try_reserve_loan`] (never waiting for capacity
/// while retaining source credit), so reciprocal full pools return `RESOURCE_EXHAUSTED` immediately
/// instead of deadlocking. When a target slot is available, the payload is copied once, the source
/// loan is returned, and the copy is committed.
///
/// Because `forward_loan` takes ownership of an already-dequeued [`ReadLoan`], dropping an unpolled
/// `forward_loan` future returns that source loan (loss accounted to the caller's drop). Callers
/// that need the frame to stay queued until the first poll should use [`forward_route`].
///
/// # Errors
///
/// [`ForwardError`]. It holds the source loan while its token remains live.
pub async fn forward_loan<'a>(
    loan: ReadLoan<'a>,
    target: &dyn UZeroCopyByteTransport,
    route: RouteHandle,
) -> Result<ForwardPath, ForwardError<'a>> {
    forward_received(loan, target, route).await
}

/// Receives a frame from `from` on `source` and forwards it to `to` on `target`.
///
/// * Dropped before the first poll, or while `source.receive_loan(from)` is still `Pending`, the
///   frame stays untouched on `source` and nothing is published to `target`.
/// * Once `source.receive_loan(from)` yields a [`ReadLoan`], same-domain adoption or cross-domain
///   borrowed-loan forwarding ([`try_reserve_loan`](UZeroCopyByteTransport::try_reserve_loan) → copy →
///   return source → commit target) runs without suspension until target commit.
///   A pending acknowledgement can suspend only after source credit is released.
///   Cancellation then cancels the receipt. Do not blindly retry a possibly issued frame.
///
/// # Errors
///
/// [`RouteForwardError::Receive`] if `source.receive_loan(from)` refuses, or
/// [`RouteForwardError::Forward`] if forwarding the received loan refuses (carrying the live
/// [`ReadLoan`] whenever the source token remains live).
pub async fn forward_route<'a>(
    source: &'a dyn UZeroCopyByteTransport,
    from: RouteHandle,
    target: &dyn UZeroCopyByteTransport,
    to: RouteHandle,
) -> Result<ForwardPath, RouteForwardError<'a>> {
    let loan = source
        .receive_loan(from)
        .await
        .map_err(|status| RouteForwardError::Receive(status.for_refusal()))?;
    forward_received(loan, target, to)
        .await
        .map_err(RouteForwardError::Forward)
}

/// What a non-blocking [`UZeroCopyByteTransport::try_receive_loan`] poll found.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "return any received loan or handle work-limit continuation"]
pub enum RxLoanPoll<'a> {
    /// The oldest frame on the route, on loan.
    Frame(ReadLoan<'a>),
    /// Nothing is queued. The caller may register a wake source and sleep.
    Empty,
    /// The attempt reached its bounded work limit (e.g. discarding malformed samples); frames may
    /// remain queued, so poll again instead of sleeping.
    WorkLimit,
}

/// The zero-copy byte capability: write a frame in place, read a frame in place.
///
/// Status: no shipping implementor yet.
///
/// A transport prepares routes in a setup method of its own, usually from a
/// [`RouteSetup`](up_core::RouteSetup). `NOT_FOUND` means that a route handle is unknown to the
/// transport or closed, and `FAILED_PRECONDITION` that the route does not work in this direction.
///
/// Implementers also implement [`LoanPort`], the transport side of the guards. For static typed
/// native loans with 64-byte alignment and layout-identity checks, see
/// [`UTypedZeroCopyTransport`](crate::UTypedZeroCopyTransport) and
/// [`TypedRoute`](crate::TypedRoute); dynamic callers write bytes inside [`WriteLoan::fill`] or
/// [`WriteLoan::fill_uninit`].
pub trait UZeroCopyByteTransport: TransportIdentity + LoanPort {
    /// The shared-memory domain of the transport's slots.
    fn domain(&self) -> ZeroCopyDomain;

    /// Attempts to loan a transmit slot without waiting.
    ///
    /// Returns `RESOURCE_EXHAUSTED` immediately when no slot is free so callers holding a source
    /// loan never wait for target capacity while retaining source credit.
    ///
    /// # Errors
    ///
    /// `NOT_FOUND` for an unknown route, `INVALID_ARGUMENT` for an oversize payload, or
    /// `RESOURCE_EXHAUSTED` when no slot is free.
    fn try_reserve_loan<'a>(&'a self, request: LoanRequest<'_>) -> Result<WriteLoan<'a>, UStatus>;

    /// Loans a transmit slot.
    ///
    /// `INVALID_ARGUMENT` for a payload longer than the route allows, and `RESOURCE_EXHAUSTED` when no
    /// slot is free and the transport does not wait for one.
    fn reserve_loan<'a: 'r, 'r>(
        &'a self,
        request: LoanRequest<'r>,
    ) -> BoxFuture<'r, Result<WriteLoan<'a>, UStatus>>;

    /// Takes the oldest frame of a route, on loan. A transport that can be woken waits for one;
    /// otherwise `UNAVAILABLE` means that none is queued. `RESOURCE_EXHAUSTED` means that the caller
    /// already holds as many loans as the route allows, and never that the queue is empty.
    fn receive_loan(&self, route: RouteHandle) -> BoxFuture<'_, Result<ReadLoan<'_>, UStatus>>;

    /// Attempts to take the oldest queued frame of `route` without waiting, distinguishing an
    /// empty queue ([`RxLoanPoll::Empty`]) from hitting a bounded work limit
    /// ([`RxLoanPoll::WorkLimit`]).
    ///
    /// # Errors
    ///
    /// `UNIMPLEMENTED` if the transport does not override non-blocking polling, `NOT_FOUND` for an
    /// unknown or closed route, `FAILED_PRECONDITION` for a send-only route, or
    /// `RESOURCE_EXHAUSTED` when the held-loan limit is reached.
    fn try_receive_loan(&self, route: RouteHandle) -> Result<RxLoanPoll<'_>, UStatus> {
        let _ = route;
        Err(UStatus::fail(
            UCode::Unimplemented,
            "this transport does not support non-blocking loan polling",
        ))
    }

    /// Runs up to `work_limit` bounded maintenance steps: reclaiming deferred return debt from
    /// [`LoanPort::defer_return_slot`], refreshing peer connections, or cleaning up dead peers.
    ///
    /// # Errors
    ///
    /// A maintenance fault or `UNIMPLEMENTED` when no service is provided.
    fn service(&self, work_limit: u32) -> Result<ServiceReport, UStatus> {
        let _ = work_limit;
        Err(UStatus::fail(
            UCode::Unimplemented,
            "no maintenance service",
        ))
    }

    /// Validates that a caller-provided [`RouteBinding`](crate::RouteBinding) agrees with this
    /// transport's live route state before [`TypedRoute::try_from_binding`](crate::TypedRoute::try_from_binding)
    /// binds to it and again before each typed operation. Require exact generation,
    /// endpoint, format, encoding and layout including pointer width and optional ABI
    /// tag. An implementation may accept a narrower direction or weaker requested
    /// alignment if the endpoint guarantees them. Never widen permissions. Recheck
    /// the handle under the lock that admits a reservation or dequeues a frame.
    ///
    /// # Errors
    ///
    /// `UNIMPLEMENTED` if the transport does not support typed binding validation, `NOT_FOUND` for
    /// an unknown or closed route, or `INVALID_ARGUMENT` / `FAILED_PRECONDITION` on mismatch.
    fn validate_binding(&self, binding: &crate::RouteBinding) -> Result<(), UStatus> {
        let _ = binding;
        Err(UStatus::fail(
            UCode::Unimplemented,
            "this transport does not support typed route binding validation",
        ))
    }
}
