// SPDX-License-Identifier: Apache-2.0
//! The owned capability: reserve, then commit an owned frame.

use super::PortRef;
use std::fmt;
use std::future::Future;
use std::io::IoSlice;
use std::ops::Deref;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use up_core::{RouteHandle, UCode, UUID};

use super::BoxFuture;
use super::classic::{ExposureWitness, SendFuture};
use super::error::{
    CommitError, Exposure, OwnedFrameError, OwnedSendError, PayloadConversionError,
};
use super::handle::TransportIdentity;
use super::spi::{ReservationPort, ReservationTicket};
use crate::attributes::UAttributes;
use crate::message::{Length, UMessage};
use crate::status::UStatus;

// Every materialized view must fit one Rust object, including on 32-bit hosts.
fn checked_total(current: usize, additional: usize) -> Result<usize, UStatus> {
    current
        .checked_add(additional)
        .filter(|&n| n <= isize::MAX.unsigned_abs())
        .ok_or_else(|| UCode::OutOfRange.into())
}

fn reserve<T>(out: &mut Vec<T>, additional: usize) -> Result<(), UStatus> {
    let count = out.len().checked_add(additional).ok_or(UCode::OutOfRange)?;
    std::alloc::Layout::array::<T>(count).map_err(|_| UCode::OutOfRange)?;
    out.try_reserve(additional)
        .map_err(|_| UCode::ResourceExhausted.into())
}

// Keep unique vectors in place until every segment has passed and every
// necessary copy has finished. Dropping this plan leaves the input intact.
enum PreparedChunk<'a> {
    Move(&'a mut Vec<u8>),
    Copy(Vec<u8>),
}

impl PreparedChunk<'_> {
    fn finish(self) -> Vec<u8> {
        match self {
            Self::Move(bytes) => std::mem::take(bytes),
            Self::Copy(bytes) => bytes,
        }
    }
}

/// Owns a single immutable byte region until the last reference drops.
/// The address, extent and contents must stay fixed. Snapshot revocable or
/// mutable inputs first. Extent checks cannot detect same-size substitutions.
pub trait StableByteOwner: Send + Sync + 'static {
    /// The entire region, borrowed from its owner.
    fn as_bytes(&self) -> &[u8];
}

/// Zero-dependency, O(1)-clone immutable byte chunk backed by shared ownership.
///
/// Move a vector or share a stable byte slice. Adapters with a mutable or
/// rebindable buffer must first take an immutable snapshot.
///
/// Use [`Self::try_as_slice`] for reads. The legacy `Deref` and `AsRef`
/// views cannot report errors and yield empty bytes for a broken owner.
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let chunk = up_rust::ByteChunk::from(b"body");
/// assert_eq!(chunk.try_as_slice()?, b"body");
/// assert_eq!(chunk.try_into_vec()?, b"body");
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
#[must_use]
pub struct ByteChunk {
    owner: ChunkOwner,
    start: usize,
    end: usize,
}

// Keep exclusive Vec recovery possible without downcasting or copying.
#[derive(Clone)]
enum ChunkOwner {
    Vector(Arc<Vec<u8>>),
    Shared(Arc<[u8]>),
    Static(&'static [u8]),
    External {
        owner: Arc<dyn StableByteOwner>,
        extent: usize,
    },
}

impl ByteChunk {
    /// Converts an owner to stable storage once. Arbitrary `AsRef` implementations
    /// cannot change the backing region between validation and delivery.
    ///
    /// ```compile_fail,E0277
    /// struct Rebindable;
    /// impl AsRef<[u8]> for Rebindable { fn as_ref(&self) -> &[u8] { b"x" } }
    /// let _ = up_rust::ByteChunk::from_owner(Rebindable);
    /// ```
    pub fn from_owner(owner: impl Into<Self>) -> Self {
        owner.into()
    }

    /// Adopt an immutable external buffer without copying its contents.
    pub fn from_shared<O: StableByteOwner>(owner: O) -> Self {
        let owner = Arc::new(owner);
        let extent = owner.as_bytes().len();
        Self {
            owner: ChunkOwner::External { owner, extent },
            start: 0,
            end: extent,
        }
    }
    /// Check the original extent and borrow the requested range in one read.
    ///
    /// # Errors
    /// A broken external owner yields FailedPrecondition.
    pub fn try_as_slice(&self) -> Result<&[u8], UStatus> {
        let bytes: &[u8] = match &self.owner {
            ChunkOwner::Vector(v) => v,
            ChunkOwner::Shared(v) => v,
            ChunkOwner::Static(v) => v,
            ChunkOwner::External { owner, extent } => {
                let view = owner.as_bytes();
                if view.len() != *extent {
                    return Err(UCode::FailedPrecondition.into());
                }
                view
            }
        };
        bytes
            .get(self.start..self.end)
            .ok_or_else(|| UCode::FailedPrecondition.into())
    }
    pub(crate) fn span(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    fn exclusive_vector(&mut self) -> Result<&mut Vec<u8>, UStatus> {
        match &mut self.owner {
            ChunkOwner::Vector(v) => {
                Arc::get_mut(v).ok_or_else(|| UCode::FailedPrecondition.into())
            }
            _ => Err(UCode::FailedPrecondition.into()),
        }
    }

    fn prepare_vec(&mut self) -> Result<PreparedChunk<'_>, UStatus> {
        if let ChunkOwner::Vector(v) = &self.owner
            && self.start == 0
            && self.end == v.len()
            && Arc::strong_count(v) == 1
        {
            return self.exclusive_vector().map(PreparedChunk::Move);
        }
        let view = self.try_as_slice()?;
        let mut bytes = Vec::new();
        reserve(&mut bytes, view.len())?;
        bytes.extend_from_slice(view);
        Ok(PreparedChunk::Copy(bytes))
    }

    /// Move a unique whole vector, or copy just the visible range.
    ///
    /// # Errors
    /// Returns the original chunk on extent drift or allocation failure.
    pub fn try_into_vec(mut self) -> Result<Vec<u8>, PayloadConversionError<Self>> {
        match self.prepare_vec() {
            Ok(prepared) => Ok(prepared.finish()),
            Err(status) => Err(PayloadConversionError::new(status, self)),
        }
    }

    /// Returns a zero-copy sub-slice within `range`, or `None` if out of bounds.
    #[must_use]
    pub fn slice(&self, start: usize, end: usize) -> Option<Self> {
        let len = self.end.saturating_sub(self.start);
        if start <= end && end <= len {
            Some(ByteChunk {
                owner: self.owner.clone(),
                start: self.start.checked_add(start)?,
                end: self.start.checked_add(end)?,
            })
        } else {
            None
        }
    }
}

impl Deref for ByteChunk {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        self.try_as_slice().unwrap_or_default()
    }
}

impl AsRef<[u8]> for ByteChunk {
    fn as_ref(&self) -> &[u8] {
        self.try_as_slice().unwrap_or_default()
    }
}

impl PartialEq for ByteChunk {
    fn eq(&self, other: &Self) -> bool {
        self.try_as_slice() == other.try_as_slice()
    }
}

impl Eq for ByteChunk {}

impl fmt::Debug for ByteChunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ByteChunk")
            .field(&Length(self.span()))
            .finish()
    }
}

impl From<Vec<u8>> for ByteChunk {
    fn from(bytes: Vec<u8>) -> Self {
        ByteChunk {
            start: 0,
            end: bytes.len(),
            owner: ChunkOwner::Vector(Arc::new(bytes)),
        }
    }
}

impl From<Arc<[u8]>> for ByteChunk {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self {
            start: 0,
            end: bytes.len(),
            owner: ChunkOwner::Shared(bytes),
        }
    }
}

impl From<&'static [u8]> for ByteChunk {
    fn from(bytes: &'static [u8]) -> Self {
        Self {
            start: 0,
            end: bytes.len(),
            owner: ChunkOwner::Static(bytes),
        }
    }
}

impl<const N: usize> From<&'static [u8; N]> for ByteChunk {
    fn from(bytes: &'static [u8; N]) -> Self {
        Self::from(bytes.as_slice())
    }
}

impl<const N: usize> From<[u8; N]> for ByteChunk {
    fn from(bytes: [u8; N]) -> Self {
        Vec::from(bytes).into()
    }
}

impl From<Box<[u8]>> for ByteChunk {
    fn from(bytes: Box<[u8]>) -> Self {
        bytes.into_vec().into()
    }
}

impl From<String> for ByteChunk {
    fn from(bytes: String) -> Self {
        bytes.into_bytes().into()
    }
}

/// A payload held as one or more owned chunks, for scatter-gather I/O.
///
/// `Debug` prints the length of each chunk and never its bytes. `OwnedPayload` is move-only:
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use up_rust::OwnedPayload;
/// let rope = OwnedPayload::from_chunks(vec![b"head".to_vec(), b"tail".to_vec()]);
/// assert_eq!(rope.try_chunks()?, [b"head", b"tail"]);
/// assert_eq!(rope.checked_contiguous()?, None);
/// assert_eq!((rope.try_len()?, rope.try_to_bytes()?), (8, b"headtail".to_vec()));
/// assert_eq!(rope.try_into_bytes()?, b"headtail");
/// # Ok(())
/// # }
/// ```
///
/// ```compile_fail,E0599
/// fn duplicate(payload: up_rust::OwnedPayload) -> (up_rust::OwnedPayload, up_rust::OwnedPayload) {
///     (payload.clone(), payload) // error: `OwnedPayload` is not `Clone`
/// }
/// ```
pub struct OwnedPayload {
    chunks: Vec<ByteChunk>,
}

impl PartialEq for OwnedPayload {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        match (self.try_chunks(), other.try_chunks()) {
            (Ok(a), Ok(b)) => a.into_iter().flatten().eq(b.into_iter().flatten()),
            _ => false,
        }
    }
}
impl Eq for OwnedPayload {}

impl OwnedPayload {
    /// A payload of one chunk that takes ownership of `bytes` without copying.
    #[must_use]
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        OwnedPayload {
            chunks: vec![ByteChunk::from(bytes)],
        }
    }

    /// A payload made of `chunks`, in order.
    #[must_use]
    pub fn from_chunks(chunks: Vec<Vec<u8>>) -> Self {
        Self::from_byte_chunks(chunks.into_iter().map(ByteChunk::from).collect())
    }

    /// Takes ownership of a rope of shared views without copying the bytes.
    #[must_use]
    pub fn from_byte_chunks(chunks: Vec<ByteChunk>) -> Self {
        OwnedPayload { chunks }
    }

    /// Borrows the shared views for zero-copy fan-out.
    #[must_use = "borrows the shared payload views"]
    pub fn byte_chunks(&self) -> &[ByteChunk] {
        &self.chunks
    }

    /// Moves out the rope and all middleware owners without copying or coalescing.
    #[must_use]
    pub fn into_byte_chunks(self) -> Vec<ByteChunk> {
        self.chunks
    }

    // The callback only fills private storage. No caller observes a prefix.
    fn visit<'a>(
        &'a self,
        mut take: impl FnMut(&'a [u8]) -> Result<(), UStatus>,
    ) -> Result<usize, UStatus> {
        let mut total = 0;
        for chunk in &self.chunks {
            let view = chunk.try_as_slice()?;
            total = checked_total(total, view.len())?;
            take(view)?;
        }
        Ok(total)
    }

    fn gather<'a, T>(
        &'a self,
        mut project: impl FnMut(&'a [u8]) -> Result<T, UStatus>,
    ) -> Result<Vec<T>, UStatus> {
        let mut out = Vec::new();
        reserve(&mut out, self.chunk_count())?;
        self.visit(|view| {
            out.push(project(view)?);
            Ok(())
        })?;
        Ok(out)
    }

    /// Borrow all chunks in order, including empty ones, after checking the entire rope.
    ///
    /// # Errors
    /// A changed extent, an unrepresentable total or a failed descriptor allocation.
    pub fn try_chunks(&self) -> Result<Vec<&[u8]>, UStatus> {
        self.gather(Ok)
    }

    /// Prepare every descriptor before starting vectored I/O. The writer may
    /// still perform a short write. Retain the descriptors to resume it.
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use std::io::Write;
    /// let rope = up_rust::OwnedPayload::from_chunks(vec![vec![1], vec![2]]);
    /// let mut output = Vec::new();
    /// let views = rope.try_io_slices()?;
    /// assert_eq!(output.write_vectored(&views)?, 2);
    /// assert_eq!(output, [1, 2]);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// As for [`Self::try_chunks`]. On Windows each length must also fit a `WSABUF`.
    pub fn try_io_slices(&self) -> Result<Vec<IoSlice<'_>>, UStatus> {
        self.gather(|view| {
            if cfg!(windows) {
                u32::try_from(view.len()).map_err(|_| UCode::OutOfRange)?;
            }
            Ok(IoSlice::new(view))
        })
    }

    /// The number of chunks.
    #[must_use]
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Check every extent and sum the visible lengths.
    ///
    /// # Errors
    /// `FailedPrecondition` for a broken owner, `OutOfRange` above `isize::MAX`.
    pub fn try_len(&self) -> Result<usize, UStatus> {
        self.visit(|_| Ok(()))
    }

    /// The saturating sum of recorded spans. Use [`Self::try_len`] before I/O.
    #[must_use]
    pub fn len(&self) -> usize {
        self.chunks
            .iter()
            .fold(0usize, |n, c| n.saturating_add(c.span()))
    }

    /// Whether the payload has no bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Borrow an empty or single-chunk rope. Only a valid fragmented rope yields `None`.
    ///
    /// # Errors
    /// Any invalid chunk or unrepresentable total, even on a fragmented rope.
    pub fn checked_contiguous(&self) -> Result<Option<&[u8]>, UStatus> {
        match self.chunks.as_slice() {
            [] => Ok(Some(&[])),
            [one] => one.try_as_slice().map(Some),
            _ => self.try_len().map(|_| None),
        }
    }

    /// Copy the entire payload after one checked read of each chunk.
    ///
    /// # Errors
    /// `FailedPrecondition` on extent drift, `OutOfRange` for an oversized object,
    /// or `ResourceExhausted` if allocation fails. No prefix escapes on failure.
    pub fn try_to_bytes(&self) -> Result<Vec<u8>, UStatus> {
        let mut out = Vec::new();
        self.visit(|view| {
            reserve(&mut out, view.len())?;
            out.extend_from_slice(view);
            Ok(())
        })?;
        Ok(out)
    }

    /// Move a unique whole vector or coalesce the checked rope.
    ///
    /// # Errors
    /// As for [`Self::try_to_bytes`], with the original rope returned intact.
    pub fn try_into_bytes(mut self) -> Result<Vec<u8>, PayloadConversionError<Self>> {
        let result = match self.chunks.as_mut_slice() {
            [only] => only.prepare_vec().map(PreparedChunk::finish),
            _ => self.try_to_bytes(),
        };
        result.map_err(|status| PayloadConversionError::new(status, self))
    }

    fn materialize_chunks(&mut self) -> Result<Vec<Vec<u8>>, UStatus> {
        let mut plan = Vec::new();
        let mut out = Vec::new();
        reserve(&mut plan, self.chunk_count())?;
        reserve(&mut out, self.chunk_count())?;
        let mut total = 0;
        for chunk in &mut self.chunks {
            total = checked_total(total, chunk.span())?;
            plan.push(chunk.prepare_vec()?);
        }
        for prepared in plan {
            out.push(prepared.finish());
        }
        Ok(out)
    }

    /// Preserve segment boundaries, moving unique whole vectors and copying shared ranges.
    ///
    /// # Errors
    /// On a changed extent, overflow or allocation failure, every owner is returned,
    /// including vectors preceding the failed chunk.
    pub fn try_into_chunks(mut self) -> Result<Vec<Vec<u8>>, PayloadConversionError<Self>> {
        self.materialize_chunks()
            .map_err(|status| PayloadConversionError::new(status, self))
    }
}

impl fmt::Debug for OwnedPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OwnedPayload ")?;
        f.debug_list()
            .entries(self.chunks.iter().map(|chunk| Length(chunk.span())))
            .finish()
    }
}

/// An owned frame: a valid header beside an optional payload.
///
/// A header has an encoding exactly when the frame has a payload, as in [`UMessage`]. A frame is
/// neither `Clone` nor `Copy`, because custody moves and is not duplicated:
///
/// ```compile_fail,E0599
/// fn fork(frame: up_rust::OwnedFrame) -> (up_rust::OwnedFrame, up_rust::OwnedFrame) {
///     (frame.clone(), frame) // error: `OwnedFrame` is not `Clone`
/// }
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct OwnedFrame {
    attributes: UAttributes,
    payload: Option<OwnedPayload>,
}

impl OwnedFrame {
    /// Checks every chunk before using its length.
    ///
    /// # Errors
    /// A changed external extent or an unrepresentable sum.
    pub fn try_payload_len(&self) -> Result<Option<usize>, UStatus> {
        self.payload().map(OwnedPayload::try_len).transpose()
    }

    /// A frame made of a header and a payload.
    ///
    /// # Errors
    ///
    /// [`OwnedFrameError`], which returns both parts, when the header breaks a rule or does not agree
    /// with the payload.
    pub fn from_parts(
        attributes: UAttributes,
        payload: Option<OwnedPayload>,
    ) -> Result<Self, OwnedFrameError> {
        match attributes.validate(payload.is_some()) {
            Ok(()) => Ok(OwnedFrame {
                attributes,
                payload,
            }),
            Err(reason) => Err(OwnedFrameError {
                reason,
                attributes,
                payload,
            }),
        }
    }

    /// Keep a single chunk by move, or join all checked segments privately.
    /// An absent payload stays absent. An empty rope is a present empty payload.
    ///
    /// # Errors
    /// Returns the original frame on extent drift, overflow or allocation failure.
    pub fn try_into_message(self) -> Result<UMessage, PayloadConversionError<Self>> {
        let Some(mut rope) = self.payload else {
            return Ok(UMessage::from_valid_parts(self.attributes, None));
        };
        let result = match rope.chunks.as_slice() {
            [] => Ok(ByteChunk::from(b"")),
            [only] => only.try_as_slice().map(|_| ()).and_then(|()| {
                rope.chunks
                    .pop()
                    .ok_or_else(|| UCode::FailedPrecondition.into())
            }),
            _ => rope.try_to_bytes().map(ByteChunk::from),
        };
        match result {
            Ok(chunk) => Ok(UMessage::from_valid_parts(self.attributes, Some(chunk))),
            Err(status) => Err(PayloadConversionError::new(
                status,
                Self {
                    attributes: self.attributes,
                    payload: Some(rope),
                },
            )),
        }
    }

    /// The message ID.
    pub fn id(&self) -> UUID {
        self.attributes.id()
    }

    /// The header.
    #[must_use = "borrows the header"]
    pub fn attributes(&self) -> &UAttributes {
        &self.attributes
    }

    /// The payload. `None` is an absent payload, which differs from an empty one.
    #[must_use]
    pub fn payload(&self) -> Option<&OwnedPayload> {
        self.payload.as_ref()
    }

    /// The payload length: `None` for an absent payload and `Some(0)` for an empty one. This is what
    /// [`UOwnedTransport::reserve_owned`] takes.
    #[must_use]
    pub fn payload_len(&self) -> Option<usize> {
        self.payload.as_ref().map(OwnedPayload::len)
    }

    /// The header and the payload, by move.
    pub fn into_parts(self) -> (UAttributes, Option<OwnedPayload>) {
        (self.attributes, self.payload)
    }
}

impl From<UMessage> for OwnedFrame {
    fn from(message: UMessage) -> Self {
        let (attributes, payload) = message.into_byte_parts();
        OwnedFrame {
            attributes,
            payload: payload.map(|chunk| OwnedPayload::from_byte_chunks(vec![chunk])),
        }
    }
}

/// Completion receipt for [`OwnedReservation::commit`] and [`crate::FilledLoan::commit`].
/// Await it within the lifetime of the transport. Retain a witness across cancellation.
/// Successful completion means delivery at the transport's documented handoff point,
/// which need not include a remote acknowledgement.
///
/// Local and shared-memory transports return [`CommitReceipt::Ready`] synchronously.
/// Asynchronous network transports validate and accept ownership of the frame synchronously, then
/// return [`CommitReceipt::Pending`] carrying a [`SendFuture`] that tracks wire acknowledgement
/// and pre/post-exposure classification.
#[derive(Debug)]
#[must_use = "await the commit receipt to observe network acknowledgement and exposure"]
pub enum CommitReceipt<'a> {
    /// Completed synchronously on handoff.
    Ready,
    /// Handed off to an asynchronous network transport; await to observe wire completion.
    Pending(SendFuture<'a>),
}

impl CommitReceipt<'_> {
    /// A committed frame has no retryable cancellation state.
    #[must_use]
    pub fn is_committed(&self) -> bool {
        matches!(self, Self::Ready)
    }

    /// Returns `None` for an already committed frame. A pending operation may
    /// have been issued even before the first poll.
    #[must_use]
    pub fn exposure(&self) -> Option<Exposure> {
        match self {
            Self::Ready => None,
            Self::Pending(fut) => Some(fut.exposure()),
        }
    }

    /// A pending operation's witness survives cancellation. Ready has already committed.
    #[must_use]
    pub fn witness(&self) -> Option<ExposureWitness> {
        match self {
            Self::Ready => None,
            Self::Pending(send) => Some(send.witness()),
        }
    }

    /// Cancels before reading the witness. `None` means already committed.
    #[must_use]
    pub fn cancel(self) -> Option<Exposure> {
        match self {
            Self::Ready => None,
            Self::Pending(send) => Some(send.cancel()),
        }
    }
}

impl Future for CommitReceipt<'_> {
    type Output = Result<(), CommitError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match &mut *self {
            CommitReceipt::Ready => Poll::Ready(Ok(())),
            CommitReceipt::Pending(fut) => {
                let result = Pin::new(fut).poll(cx);
                if let Poll::Ready(Ok(())) = result {
                    *self = Self::Ready;
                }
                result
            }
        }
    }
}

/// Room for one frame. [`OwnedReservation::commit`] and [`OwnedReservation::abort`] consume it, and
/// dropping it aborts it.
///
/// ```compile_fail,E0599
/// fn duplicate(res: up_rust::OwnedReservation<'_>) {
///     let _ = res.clone(); // error: `OwnedReservation` is not `Clone`
/// }
/// ```
#[must_use = "dropping a reservation aborts it"]
pub struct OwnedReservation<'a> {
    transport: PortRef<'a, dyn UOwnedTransport + 'a>,
    ticket: Option<ReservationTicket>,
    payload_len: Option<usize>,
}

impl<'a> OwnedReservation<'a> {
    pub(super) fn new(transport: &'a dyn UOwnedTransport, ticket: ReservationTicket) -> Self {
        OwnedReservation {
            transport: PortRef::Borrowed(transport),
            payload_len: ticket.payload_len(),
            ticket: Some(ticket),
        }
    }

    pub(super) fn share(
        mut self,
        owner: Arc<dyn UOwnedTransport>,
    ) -> Result<OwnedReservation<'static>, UStatus> {
        if !std::ptr::addr_eq(&*self.transport, Arc::as_ptr(&owner))
            || (*self.transport).concrete_port() != (*owner).concrete_port()
        {
            return Err(UCode::FailedPrecondition.into());
        }
        Ok(OwnedReservation {
            transport: PortRef::Shared(owner),
            payload_len: self.payload_len,
            ticket: self.ticket.take(),
        })
    }

    /// The most payload bytes that the frame may have, or `None` when it was reserved without a
    /// payload.
    #[must_use]
    pub fn payload_len(&self) -> Option<usize> {
        self.payload_len
    }

    /// Hands the frame over. The payload may be shorter than the reservation, but it must be present
    /// exactly when one was reserved. The reservation is consumed in every case.
    ///
    /// Local and shared-memory transports return [`CommitReceipt::Ready`]. Asynchronous network
    /// transports return [`CommitReceipt::Pending`] carrying a [`SendFuture`] for wire completion.
    ///
    /// # Errors
    ///
    /// [`OwnedSendError`], with the exact frame. `INVALID_ARGUMENT` when the payload does not match the
    /// reservation, otherwise the transport's refusal.
    pub fn commit(mut self, frame: OwnedFrame) -> Result<CommitReceipt<'a>, OwnedSendError> {
        let len = match frame.try_payload_len() {
            Ok(len) => len,
            Err(e) => return Err(OwnedSendError::not_exposed(e, frame)),
        };
        let fits = match (self.payload_len, len) {
            (None, None) => true,
            (Some(reserved), Some(len)) => len <= reserved,
            _ => false,
        };
        if !fits {
            // Dropping `self` aborts the reservation.
            let status = UStatus::fail(
                UCode::InvalidArgument,
                format!(
                    "a payload of {:?} bytes does not match a reservation of {:?}",
                    frame.payload_len(),
                    self.payload_len
                ),
            );
            return Err(OwnedSendError::not_exposed(status, frame));
        }
        match self.ticket.take() {
            Some(ticket) => match &self.transport {
                PortRef::Borrowed(port) => port.commit_reserved(ticket, frame),
                PortRef::Shared(port) => port.clone().commit_reserved_owned(ticket, frame),
            },
            None => {
                let status = UStatus::fail(UCode::Internal, "the reservation has no ticket");
                Err(OwnedSendError::not_exposed(status, frame))
            }
        }
    }

    /// Releases the reservation unused.
    pub fn abort(self) {}
}

impl fmt::Debug for OwnedReservation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnedReservation")
            .field("transport", &self.transport.transport_id())
            .field("payload_len", &self.payload_len)
            .finish_non_exhaustive()
    }
}

impl Drop for OwnedReservation<'_> {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket.take() {
            self.transport.abort_reserved(ticket);
        }
    }
}

/// The owned transport capability: wait for room, then hand the frame over in one synchronous step.
///
/// Status: no shipping implementor yet.
///
/// A transport prepares routes in a setup method of its own, usually from an
/// [`OwnedRouteConfig`](super::OwnedRouteConfig). `NOT_FOUND` means that a route handle is unknown to
/// the transport, and `FAILED_PRECONDITION` that the route does not work in this direction.
///
/// Implementers also implement [`ReservationPort`], the transport side of [`OwnedReservation`].
pub trait UOwnedTransport: TransportIdentity + ReservationPort {
    /// Reserves room for one frame with a payload of up to `payload_len` bytes, or without a payload.
    ///
    /// `INVALID_ARGUMENT` for a payload longer than the route allows, and `RESOURCE_EXHAUSTED` when
    /// there is no room and the transport does not wait for any.
    fn reserve_owned(
        &self,
        route: RouteHandle,
        payload_len: Option<usize>,
    ) -> BoxFuture<'_, Result<OwnedReservation<'_>, UStatus>>;

    /// Takes the oldest frame of a route. A transport that can be woken waits for one; otherwise
    /// `UNAVAILABLE` means that none is queued.
    fn receive_owned(&self, route: RouteHandle) -> BoxFuture<'_, Result<OwnedFrame, UStatus>>;
}

/// The frame is recoverable only on synchronous refusal.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "inspect custody and exposure before retrying"]
pub enum OwnedSendFailure {
    /// The exact frame and refusal. Check exposure before attempting another send.
    Returned(OwnedSendError),
    /// The transport already took custody.
    Completion(CommitError),
}
impl OwnedSendFailure {
    /// Drops any returned frame and keeps the settled [`CommitError`] with exposure.
    pub fn abandon(self) -> CommitError {
        match self {
            Self::Returned(error) => error.abandon(),
            Self::Completion(error) => error,
        }
    }
}
impl fmt::Display for OwnedSendFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Returned(e) => e.fmt(f),
            Self::Completion(e) => e.fmt(f),
        }
    }
}
#[derive(Default)]
struct Handoff {
    committing: std::sync::atomic::AtomicBool,
    receipt: std::sync::OnceLock<Result<ExposureWitness, Exposure>>,
}
/// Observation that survives cancellation of a fused owned send.
/// During synchronous handoff the conservative snapshot is uncertain.
/// After dropping the operation a pending adapter's own witness is authoritative.
#[derive(Clone)]
#[must_use]
pub struct OwnedSendWitness(Arc<Handoff>);
impl OwnedSendWitness {
    /// Read after cancellation has completed or the result is available.
    pub fn exposure(&self) -> Exposure {
        let entering = self.0.committing.load(std::sync::atomic::Ordering::Acquire);
        match self.0.receipt.get() {
            Some(Ok(w)) => w.exposure(),
            Some(Err(e)) => *e,
            None if entering => Exposure::Uncertain,
            None => Exposure::NotExposed,
        }
    }
}
impl fmt::Debug for OwnedSendWitness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OwnedSendWitness")
            .field(&self.exposure())
            .finish()
    }
}
/// An owned reservation, synchronous commit and completion in one cancellable operation.
#[must_use = "poll to send or cancel explicitly"]
pub struct OwnedSendFuture {
    inner: BoxFuture<'static, Result<(), OwnedSendFailure>>,
    witness: OwnedSendWitness,
}
impl fmt::Debug for OwnedSendFuture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OwnedSendFuture")
            .field(&self.witness)
            .finish()
    }
}
impl OwnedSendFuture {
    /// Keep a witness when racing this operation against another future.
    pub fn witness(&self) -> OwnedSendWitness {
        self.witness.clone()
    }
    /// Cancel the inner operation before sampling the final witness.
    pub fn cancel(self) -> Exposure {
        let witness = self.witness();
        drop(self);
        witness.exposure()
    }
}
impl Future for OwnedSendFuture {
    type Output = Result<(), OwnedSendFailure>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.inner.as_mut().poll(cx)
    }
}
/// Convenience API for senders that can relinquish their frame on cancellation.
pub trait UOwnedTransportExt: UOwnedTransport + 'static {
    /// Fuse reserve and handoff. Use `UOwnedTransportExt::send_owned` to disambiguate Classic.
    fn send_owned(self: Arc<Self>, route: RouteHandle, frame: OwnedFrame) -> OwnedSendFuture {
        let state = Arc::new(Handoff::default());
        let witness = OwnedSendWitness(state.clone());
        let inner = Box::pin(async move {
            let len = match frame.try_payload_len() {
                Ok(n) => n,
                Err(e) => {
                    return Err(OwnedSendFailure::Returned(OwnedSendError::not_exposed(
                        e, frame,
                    )));
                }
            };
            let reservation = match self.reserve_owned(route, len).await {
                Ok(r) => r,
                Err(e) => {
                    return Err(OwnedSendFailure::Returned(OwnedSendError::not_exposed(
                        e, frame,
                    )));
                }
            };
            state
                .committing
                .store(true, std::sync::atomic::Ordering::Release);
            let receipt = match reservation.commit(frame) {
                Ok(r) => r,
                Err(e) => {
                    let _ = state.receipt.set(Err(e.exposure()));
                    return Err(OwnedSendFailure::Returned(e));
                }
            };
            let _ = state
                .receipt
                .set(receipt.witness().ok_or(Exposure::Uncertain));
            receipt.await.map_err(OwnedSendFailure::Completion)
        });
        OwnedSendFuture { inner, witness }
    }
}
impl<T: UOwnedTransport + ?Sized + 'static> UOwnedTransportExt for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_and_descriptor_limits_are_checked_without_allocating() {
        let max = isize::MAX as usize;
        assert_eq!(checked_total(max.saturating_sub(1), 1), Ok(max));
        assert_eq!(checked_total(max, 1), Err(UCode::OutOfRange.into()));
        assert_eq!(checked_total(usize::MAX, 1), Err(UCode::OutOfRange.into()));
        let mut views = Vec::<IoSlice<'_>>::new();
        assert_eq!(reserve(&mut views, max), Err(UCode::OutOfRange.into()));
        assert_eq!(views.capacity(), 0);
    }

    #[test]
    fn truncated_range_is_refused_without_copying_a_prefix() {
        let mut chunk = ByteChunk::from(b"abc");
        chunk.end = 4;
        assert_eq!(chunk.try_as_slice(), Err(UCode::FailedPrecondition.into()));
        let rope = OwnedPayload::from_byte_chunks(vec![ByteChunk::from(b"A"), chunk]);
        assert_eq!(rope.try_to_bytes(), Err(UCode::FailedPrecondition.into()));
        assert_eq!(rope.try_chunks(), Err(UCode::FailedPrecondition.into()));
    }
}
