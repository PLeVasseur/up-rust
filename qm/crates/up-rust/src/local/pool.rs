// SPDX-License-Identifier: Apache-2.0
//! The slots behind the zero-copy capability of [`InMemoryTransport`](super::InMemoryTransport).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use up_core::frame::{PayloadSizing, TransportOrigin};
use up_core::{RouteHandle, RouteSetup, UCode};

use super::lock;
use crate::attributes::UAttributes;
use crate::status::UStatus;
use crate::transport::spi::{FillRefused, LoanToken};
use crate::transport::{LoanRequest, ZeroCopyDomain};

/// Room to move the payload to the largest alignment that a route can ask for.
const ALIGN_ROOM: usize = 4095;

/// Allocates a zeroed byte buffer using 4 KiB chunks to avoid byte-by-byte resize overhead.
fn zeroed_vec(len: usize) -> Result<Vec<u8>, UStatus> {
    const ZERO_CHUNK: [u8; 4096] = [0u8; 4096];
    let mut buf = Vec::new();
    buf.try_reserve_exact(len).map_err(|_| {
        UStatus::fail(
            UCode::ResourceExhausted,
            "cannot allocate zero-copy slot buffer",
        )
    })?;
    let mut remaining = len;
    while remaining > 0 {
        let step = remaining.min(ZERO_CHUNK.len());
        if let Some(chunk) = ZERO_CHUNK.get(..step) {
            buf.extend_from_slice(chunk);
        }
        remaining = remaining.saturating_sub(step);
    }
    Ok(buf)
}

/// Who holds a slot. The origin is that of the transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Custody {
    Free,
    Writing(TransportOrigin),
    /// A fill closure has the bytes, and every other access is refused.
    Filling(TransportOrigin),
    Queued,
    Reading(TransportOrigin),
    /// A terminal drop could not return the slot immediately; retained for `service_returns`.
    ReturnPending(TransportOrigin),
    /// Generation reached `u64::MAX`; permanently retired so generations never wrap.
    Retired,
}

/// The frame in a slot.
#[derive(Debug)]
struct Frame {
    identity: Option<Arc<crate::typed::BindingIdentity>>,
    route: RouteHandle,
    sizing: PayloadSizing,
    attributes: UAttributes,
    payload_len: Option<usize>,
}

#[derive(Debug)]
struct Slot {
    generation: u64,
    custody: Custody,
    /// The key of the live token. `None` while the slot is free, queued or retired.
    key: Option<u64>,
    frame: Option<Frame>,
    /// Where the payload starts.
    offset: usize,
    /// `None` only while a fill closure has them. All zero while the slot is free.
    bytes: Option<Arc<Vec<u8>>>,
}

fn refused_token() -> UStatus {
    UStatus::fail(
        UCode::FailedPrecondition,
        "unknown, consumed or busy loan token",
    )
}

impl Slot {
    /// Wipes the slot and advances its generation without wrapping.
    ///
    /// Returns any detached [`Frame`] so callers can drop it outside the pool lock.
    fn release(&mut self) -> Option<Frame> {
        self.key = None;
        let frame = self.frame.take();
        if let Some(bytes) = &mut self.bytes {
            match Arc::get_mut(bytes) {
                Some(buf) => zeroize::Zeroize::zeroize(buf.as_mut_slice()),
                None => {
                    let len = bytes.len();
                    *bytes = Arc::new(zeroed_vec(len).unwrap_or_else(|_| vec![0; len]));
                }
            }
        }
        match self.generation.checked_add(1) {
            Some(next) => {
                self.generation = next;
                self.custody = Custody::Free;
            }
            None => {
                self.custody = Custody::Retired;
            }
        }
        frame
    }

    fn is_held(&self, token: &LoanToken, custody: Custody) -> bool {
        self.key == Some(token.key())
            && self.generation == token.generation()
            && self.custody == custody
    }
}

#[derive(Debug, Default)]
struct State {
    slots: Vec<Slot>,
    /// Each pending slot appears once. Service work is independent of pool capacity.
    returns: VecDeque<usize>,
    /// Committed slots per route, oldest first. Entries are pre-allocated on route setup.
    queues: BTreeMap<RouteHandle, VecDeque<usize>>,
}

impl State {
    fn slot(&mut self, token: &LoanToken, custody: Custody) -> Result<&mut Slot, UStatus> {
        usize::try_from(token.slot())
            .ok()
            .and_then(|index| self.slots.get_mut(index))
            .filter(|slot| slot.is_held(token, custody))
            .ok_or_else(refused_token)
    }

    /// Pushes `token`'s slot index into a pre-allocated route queue without allocating.
    fn enqueue(&mut self, route: RouteHandle, token: &LoanToken) -> Result<(), UStatus> {
        let index = usize::try_from(token.slot()).map_err(|_| refused_token())?;
        let queue = self
            .queues
            .get_mut(&route)
            .ok_or_else(|| UStatus::fail(UCode::NotFound, "no such loan route queue"))?;
        queue.push_back(index);
        Ok(())
    }
}

/// A fixed pool of equal slots: one zero-copy domain.
///
/// Each pool has a [`ZeroCopyDomain`] of its own. Transports that share a pool can adopt each other's
/// loans without a copy. `ZeroCopyPool` is move-only (shared by `Arc`):
///
/// ```
/// use up_rust::ZeroCopyPool;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let pool = ZeroCopyPool::try_new(4, 256)?;
/// assert_eq!((pool.slot_count(), pool.slot_size(), pool.free_slots()), (4, 256, 4));
/// assert_ne!(pool.domain(), ZeroCopyPool::try_new(4, 256)?.domain());
/// # Ok(())
/// # }
/// ```
///
/// ```compile_fail,E0277
/// fn assert_clone<T: Clone>() {}
/// assert_clone::<up_rust::ZeroCopyPool>();
/// ```
pub struct ZeroCopyPool {
    domain: ZeroCopyDomain,
    slot_size: usize,
    state: Mutex<State>,
}

impl ZeroCopyPool {
    /// A pool of `slots` slots for payloads of up to `slot_size` bytes, in a new domain.
    ///
    /// # Errors
    ///
    /// `INVALID_ARGUMENT` if `slots` or `slot_size` overflows alignment padding or allocator bounds,
    /// or `RESOURCE_EXHAUSTED` if allocation fails or the domain identity space is exhausted.
    pub fn try_new(slots: usize, slot_size: usize) -> Result<Arc<Self>, UStatus> {
        let max_alloc = usize::try_from(isize::MAX).unwrap_or(usize::MAX);
        if u32::try_from(slots).is_err() {
            return Err(UStatus::fail(
                UCode::InvalidArgument,
                "slot count exceeds u32 index bound",
            ));
        }
        let stride = slot_size.checked_add(ALIGN_ROOM).ok_or_else(|| {
            UStatus::fail(
                UCode::InvalidArgument,
                "slot size overflows alignment padding",
            )
        })?;
        if stride > max_alloc {
            return Err(UStatus::fail(
                UCode::InvalidArgument,
                "slot size exceeds allocator limit",
            ));
        }
        let _total = slots
            .checked_mul(stride)
            .filter(|&bytes| bytes <= max_alloc)
            .ok_or_else(|| {
                UStatus::fail(
                    UCode::InvalidArgument,
                    "pool byte size exceeds allocator limit",
                )
            })?;

        let domain = ZeroCopyDomain::try_issue()?;
        let mut vec_slots = Vec::new();
        vec_slots.try_reserve_exact(slots).map_err(|_| {
            UStatus::fail(
                UCode::ResourceExhausted,
                "cannot allocate zero-copy slot table",
            )
        })?;
        for _ in 0..slots {
            let buf = zeroed_vec(stride)?;
            vec_slots.push(Slot {
                generation: 0,
                custody: Custody::Free,
                key: None,
                frame: None,
                offset: 0,
                bytes: Some(Arc::new(buf)),
            });
        }

        let mut returns = VecDeque::new();
        returns.try_reserve_exact(slots).map_err(|_| {
            UStatus::fail(
                UCode::ResourceExhausted,
                "cannot allocate deferred return queue",
            )
        })?;
        Ok(Arc::new(ZeroCopyPool {
            domain,
            slot_size,
            state: Mutex::new(State {
                slots: vec_slots,
                returns,
                queues: BTreeMap::new(),
            }),
        }))
    }

    /// The domain.
    #[must_use]
    pub fn domain(&self) -> ZeroCopyDomain {
        self.domain
    }

    /// The longest payload of one slot in bytes.
    #[must_use]
    pub fn slot_size(&self) -> usize {
        self.slot_size
    }

    /// The number of slots.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        lock(&self.state).slots.len()
    }

    /// The number of free slots. A slot is free again when its write loan is aborted or its read loan
    /// is returned (or reclaimed via [`service_returns`](Self::service_returns)). A committed slot
    /// stays in use while it is queued and read.
    #[must_use]
    pub fn free_slots(&self) -> usize {
        let state = lock(&self.state);
        state
            .slots
            .iter()
            .filter(|slot| slot.custody == Custody::Free)
            .count()
    }

    /// The number of slots held as deferred return debt awaiting [`service_returns`](Self::service_returns).
    #[must_use]
    pub fn pending_returns(&self) -> usize {
        lock(&self.state).returns.len()
    }

    /// Reclaims at most `work_limit` deferred slots in FIFO order, wiping each slot and
    /// advancing its generation. Drop detached frames outside the lock.
    #[must_use]
    pub fn service_returns(&self, work_limit: usize) -> usize {
        let mut reclaimed = 0usize;
        for _ in 0..work_limit {
            let detached = {
                let mut state = lock(&self.state);
                let Some(index) = state.returns.pop_front() else {
                    break;
                };
                let Some(slot) = state.slots.get_mut(index) else {
                    break;
                };
                slot.release()
            };
            drop(detached);
            reclaimed = reclaimed.saturating_add(1);
        }
        reclaimed
    }

    /// Pre-allocates the route queue for `route` at route-setup time so `commit` and `adopt` never
    /// allocate.
    pub(super) fn prepare_route_queue(&self, route: RouteHandle) -> Result<(), UStatus> {
        let mut state = lock(&self.state);
        if state.queues.contains_key(&route) {
            return Ok(());
        }
        let slot_count = state.slots.len();
        let mut queue = VecDeque::new();
        queue.try_reserve_exact(slot_count).map_err(|_| {
            UStatus::fail(
                UCode::ResourceExhausted,
                "cannot pre-allocate zero-copy route queue",
            )
        })?;
        state.queues.insert(route, queue);
        Ok(())
    }

    pub(super) fn close_route_queue(&self, route: RouteHandle) -> Result<(), UStatus> {
        let mut state = lock(&self.state);
        if state
            .slots
            .iter()
            .any(|slot| slot.frame.as_ref().is_some_and(|f| f.route == route))
        {
            return Err(UCode::FailedPrecondition.into());
        }
        state
            .queues
            .remove(&route)
            .ok_or_else(super::unknown_route)?;
        Ok(())
    }

    pub(super) fn reserve(
        &self,
        owner: TransportOrigin,
        request: &LoanRequest<'_>,
        setup: &RouteSetup,
        identity: Option<Arc<crate::typed::BindingIdentity>>,
    ) -> Result<LoanToken, UStatus> {
        let align = usize::try_from(setup.align()).unwrap_or(usize::MAX);
        let attributes = request.attributes().clone();
        let mut state = lock(&self.state);
        // Close may have won after the caller took its route snapshot.
        if !state.queues.contains_key(&request.route()) {
            return Err(super::unknown_route());
        }
        let free = state
            .slots
            .iter_mut()
            .zip(0_u32..)
            .find(|(slot, _)| slot.custody == Custody::Free);
        let Some((slot, index)) = free else {
            return Err(UStatus::fail(
                UCode::ResourceExhausted,
                "no free zero-copy slot",
            ));
        };
        let offset = slot
            .bytes
            .as_ref()
            .map_or(usize::MAX, |bytes| bytes.as_ptr().align_offset(align));
        if offset > ALIGN_ROOM {
            return Err(UStatus::fail(UCode::Internal, "cannot align the slot"));
        }
        let token = LoanToken::try_issue(index, slot.generation)?;
        slot.custody = Custody::Writing(owner);
        slot.key = Some(token.key());
        slot.offset = offset;
        slot.frame = Some(Frame {
            identity,
            route: request.route(),
            sizing: setup.sizing(),
            attributes,
            payload_len: request.payload_len(),
        });
        Ok(token)
    }

    /// Lends the payload bytes to `fill` without holding the lock.
    pub(super) fn fill(
        &self,
        owner: TransportOrigin,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut [u8]),
    ) -> Result<(), FillRefused> {
        let (bytes, range) = {
            let mut state = lock(&self.state);
            let slot = state
                .slot(token, Custody::Writing(owner))
                .map_err(FillRefused::Status)?;
            let len = slot.frame.as_ref().and_then(|frame| frame.payload_len);
            let end = slot.offset.saturating_add(len.unwrap_or(0));
            let bytes = slot.bytes.take();
            let bytes = bytes.ok_or_else(|| FillRefused::Status(refused_token()))?;
            slot.custody = Custody::Filling(owner);
            (bytes, slot.offset..end)
        };
        let mut lent = Lent {
            pool: self,
            owner,
            token,
            bytes,
        };
        // Nobody else has a transmit slot's bytes, so this is in place.
        match Arc::get_mut(&mut lent.bytes).and_then(|bytes| bytes.get_mut(range)) {
            Some(payload) => {
                fill(payload);
                Ok(())
            }
            None => Err(FillRefused::Status(UStatus::fail(
                UCode::Internal,
                "the slot is shared or too short",
            ))),
        }
    }

    // During adoption the caller has handed off its only token. A normal
    // refusal gives it back. On unwind return only that exact Reading slot.
    pub(super) fn with_read_custody(
        &self,
        token: &LoanToken,
        adopt: impl FnOnce(&UAttributes) -> Result<(), UStatus>,
    ) -> Result<(), UStatus> {
        struct ReturnRead<'a> {
            pool: &'a ZeroCopyPool,
            token: &'a LoanToken,
            source: Option<TransportOrigin>,
        }
        impl Drop for ReturnRead<'_> {
            fn drop(&mut self) {
                if let Some(source) = self.source {
                    let _ = self.pool.release(source, self.token, false);
                }
            }
        }
        let source = {
            let state = lock(&self.state);
            let slot = usize::try_from(token.slot())
                .ok()
                .and_then(|index| state.slots.get(index))
                .filter(|s| s.generation == token.generation() && s.key == Some(token.key()))
                .ok_or_else(refused_token)?;
            let Custody::Reading(source) = slot.custody else {
                return Err(refused_token());
            };
            source
        };
        let mut guard = ReturnRead {
            pool: self,
            token,
            source: Some(source),
        };
        let result = self
            .header(token, Custody::Reading(source))
            .and_then(|header| adopt(&header));
        guard.source = None;
        result
    }

    pub(super) fn writing_header(
        &self,
        owner: TransportOrigin,
        token: &LoanToken,
    ) -> Result<UAttributes, UStatus> {
        self.header(token, Custody::Writing(owner))
    }

    fn header(&self, token: &LoanToken, custody: Custody) -> Result<UAttributes, UStatus> {
        let mut state = lock(&self.state);
        let slot = state.slot(token, custody)?;
        Ok(slot
            .frame
            .as_ref()
            .ok_or_else(refused_token)?
            .attributes
            .clone())
    }
    pub(super) fn commit(
        &self,
        owner: TransportOrigin,
        token: &LoanToken,
        written: Option<usize>,
    ) -> Result<(), UStatus> {
        let mut dropped_frame = None;
        let outcome = {
            let mut state = lock(&self.state);
            let slot = state.slot(token, Custody::Writing(owner))?;
            let as_u32 = |len: Option<usize>| len.map(|len| u32::try_from(len).unwrap_or(u32::MAX));
            let route = slot.frame.as_ref().and_then(|frame| {
                frame
                    .sizing
                    .admits(as_u32(frame.payload_len), as_u32(written))
                    .then_some(frame.route)
            });
            if let Some(route) = route {
                if !state.queues.contains_key(&route) {
                    if let Ok(slot) = state.slot(token, Custody::Writing(owner)) {
                        dropped_frame = slot.release();
                    }
                    Err(UStatus::fail(UCode::NotFound, "no such loan route queue"))
                } else {
                    let slot = state.slot(token, Custody::Writing(owner))?;
                    if let Some(frame) = &mut slot.frame {
                        frame.payload_len = written;
                    }
                    slot.custody = Custody::Queued;
                    slot.key = None;
                    state.enqueue(route, token)
                }
            } else {
                dropped_frame = slot.release();
                Err(UStatus::fail(
                    UCode::InvalidArgument,
                    "the route does not admit this payload length",
                ))
            }
        };
        drop(dropped_frame);
        outcome
    }

    /// Gives a slot back from `Writing` or `Reading`.
    pub(super) fn release(
        &self,
        owner: TransportOrigin,
        token: &LoanToken,
        writing: bool,
    ) -> Result<(), UStatus> {
        let custody = if writing {
            Custody::Writing(owner)
        } else {
            Custody::Reading(owner)
        };
        let dropped_frame = {
            let mut state = lock(&self.state);
            state.slot(token, custody)?.release()
        };
        drop(dropped_frame);
        Ok(())
    }

    /// Records a refused received-slot token as deferred return debt without reclaiming the slot.
    pub(super) fn defer_return(&self, owner: TransportOrigin, token: &LoanToken) {
        let mut state = lock(&self.state);
        if let Ok(slot) = state.slot(token, Custody::Reading(owner)) {
            slot.custody = Custody::ReturnPending(owner);
            // State::slot has already checked the index and exclusive Reading state.
            if let Ok(index) = usize::try_from(token.slot()) {
                state.returns.push_back(index);
            }
        }
    }

    /// The oldest committed frame of `route`.
    pub(super) fn receive(
        &self,
        owner: TransportOrigin,
        route: RouteHandle,
    ) -> Result<Option<(LoanToken, UAttributes, Option<usize>)>, UStatus> {
        let mut state = lock(&self.state);
        let Some(queue) = state.queues.get_mut(&route) else {
            return Ok(None);
        };
        let Some(&index) = queue.front() else {
            return Ok(None);
        };
        let Some(slot) = state.slots.get(index) else {
            return Ok(None);
        };
        let Some(frame) = slot.frame.as_ref() else {
            return Ok(None);
        };
        let slot_u32 = u32::try_from(index).map_err(|_| refused_token())?;
        let token = LoanToken::try_issue(slot_u32, slot.generation)?;
        let attributes = frame.attributes.clone();
        let payload_len = frame.payload_len;
        let _ = state.queues.get_mut(&route).and_then(VecDeque::pop_front);
        if let Some(slot) = state.slots.get_mut(index) {
            slot.custody = Custody::Reading(owner);
            slot.key = Some(token.key());
        }
        Ok(Some((token, attributes, payload_len)))
    }

    /// Shows the payload without holding the lock. It is immutable while it is loaned, so readers share
    /// one handle to it.
    pub(super) fn read(
        &self,
        owner: TransportOrigin,
        token: &LoanToken,
        visit: &mut dyn FnMut(Option<&[u8]>),
    ) -> Result<(), UStatus> {
        let (bytes, range) = {
            let mut state = lock(&self.state);
            let slot = state.slot(token, Custody::Reading(owner))?;
            let len = slot.frame.as_ref().and_then(|frame| frame.payload_len);
            let range = len.map(|len| slot.offset..slot.offset.saturating_add(len));
            (slot.bytes.clone().ok_or_else(refused_token)?, range)
        };
        visit(range.and_then(|range| bytes.get(range)));
        Ok(())
    }

    /// Moves a slot that any transport of this pool reads to the queue of `route`. The payload has to
    /// fit the new route as it lies, and generation overflow refuses without mutating custody.
    pub(super) fn adopt(
        &self,
        token: &LoanToken,
        route: RouteHandle,
        setup: &RouteSetup,
        identity: Option<&crate::typed::BindingIdentity>,
    ) -> Result<(), UStatus> {
        let mut state = lock(&self.state);
        if !state.queues.contains_key(&route) {
            return Err(UStatus::fail(UCode::NotFound, "no such loan route queue"));
        }
        let slot = usize::try_from(token.slot())
            .ok()
            .and_then(|index| state.slots.get_mut(index))
            .filter(|slot| {
                slot.key == Some(token.key())
                    && slot.generation == token.generation()
                    && matches!(slot.custody, Custody::Reading(_))
            })
            .ok_or_else(refused_token)?;
        let longest = usize::try_from(setup.max_payload_len()).unwrap_or(usize::MAX);
        let frame = slot.frame.as_ref().ok_or_else(refused_token)?;
        if identity.is_some() && identity != frame.identity.as_deref() {
            return Err(UStatus::fail(
                UCode::FailedPrecondition,
                "adoption would change typed route identity",
            ));
        }
        let len = frame.payload_len;
        let start = slot.bytes.as_ref().and_then(|b| b.get(slot.offset..));
        let align = usize::try_from(setup.align()).unwrap_or(usize::MAX);
        if (setup.sizing() == PayloadSizing::Fixed && len != Some(longest))
            || len.is_some_and(|len| len > longest)
            || start.is_none_or(|payload| payload.as_ptr().align_offset(align) != 0)
        {
            return Err(UStatus::fail(
                UCode::FailedPrecondition,
                "the slot does not meet the length or alignment of the route",
            ));
        }
        let Some(next_gen) = slot.generation.checked_add(1) else {
            return Err(UStatus::fail(
                UCode::ResourceExhausted,
                "slot generation exhausted",
            ));
        };
        slot.generation = next_gen;
        slot.custody = Custody::Queued;
        slot.key = None;
        if let Some(frame) = &mut slot.frame {
            frame.route = route;
            frame.sizing = setup.sizing();
        }
        state.enqueue(route, token)
    }

    /// Frees the queued slots of the routes of `owner`, whose transport is gone.
    pub(super) fn drop_queues(&self, owner: TransportOrigin) {
        let mut dropped_frames = Vec::new();
        {
            let mut state = lock(&self.state);
            let state = &mut *state;
            state.queues.retain(|route, queue| {
                if route.origin() != owner {
                    return true;
                }
                for index in queue.drain(..) {
                    if let Some(slot) = state.slots.get_mut(index)
                        && let Some(frame) = slot.release()
                    {
                        dropped_frames.push(frame);
                    }
                }
                false
            });
        }
        drop(dropped_frames);
    }
}

/// Prints sizes and counts, never payload bytes.
impl std::fmt::Debug for ZeroCopyPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZeroCopyPool")
            .field("domain", &self.domain)
            .field("slot_size", &self.slot_size)
            .field("slot_count", &self.slot_count())
            .field("free_slots", &self.free_slots())
            .field("pending_returns", &self.pending_returns())
            .finish()
    }
}

/// The bytes that a fill closure has. Dropping it, also while unwinding, puts them back.
struct Lent<'p> {
    pool: &'p ZeroCopyPool,
    owner: TransportOrigin,
    token: &'p LoanToken,
    bytes: Arc<Vec<u8>>,
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.pool.state);
        if let Ok(slot) = state.slot(self.token, Custody::Filling(self.owner)) {
            slot.bytes = Some(std::mem::take(&mut self.bytes));
            slot.custody = Custody::Writing(self.owner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use up_core::frame::AdmissionPath;
    use up_core::{RouteDirection, UUri, UuidIssuer};

    #[test]
    fn slot_retires_at_u32_max_instead_of_wrapping() {
        let pool = match ZeroCopyPool::try_new(1, 32) {
            Ok(pool) => pool,
            Err(_) => return,
        };
        let mut state = lock(&pool.state);
        if let Some(slot) = state.slots.get_mut(0) {
            slot.generation = u64::MAX;
            slot.custody = Custody::Writing(TransportOrigin(1));
            let _ = slot.release();
            assert_eq!(slot.custody, Custody::Retired);
            assert_eq!(slot.generation, u64::MAX);
        }
        drop(state);
        assert_eq!(pool.free_slots(), 0);
    }

    #[test]
    fn adopt_at_u32_max_refuses_without_mutating_custody() {
        let Ok(pool) = ZeroCopyPool::try_new(1, 64) else {
            return;
        };
        let Ok(setup) = RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            8,
            64,
        ) else {
            return;
        };
        let route = RouteHandle::new(TransportOrigin(1), 0, 0);
        assert_eq!(pool.prepare_route_queue(route), Ok(()));
        let Ok(topic) = "/10AB/1/1/8001".parse::<UUri>() else {
            return;
        };
        let Ok(id) = UuidIssuer::empty().issue(0, 1_000, 1) else {
            return;
        };
        let Ok(attrs) = UAttributes::publish(id, topic) else {
            return;
        };
        let Ok(token) = LoanToken::try_issue(0, u64::MAX) else {
            return;
        };
        {
            let mut state = lock(&pool.state);
            if let Some(slot) = state.slots.get_mut(0) {
                slot.generation = u64::MAX;
                slot.custody = Custody::Reading(TransportOrigin(1));
                slot.key = Some(token.key());
                slot.offset = slot
                    .bytes
                    .as_ref()
                    .map_or(0, |b| b.as_ptr().align_offset(8));
                slot.frame = Some(Frame {
                    route,
                    sizing: setup.sizing(),
                    identity: None,
                    attributes: attrs,
                    payload_len: None,
                });
            }
        }
        let err = pool.adopt(&token, route, &setup, None);
        assert_eq!(
            err.err().and_then(|s| s.canonical_code()),
            Some(UCode::ResourceExhausted)
        );
        let state = lock(&pool.state);
        assert_eq!(
            state.slots.first().map(|s| s.custody),
            Some(Custody::Reading(TransportOrigin(1)))
        );
    }

    #[test]
    fn commit_checks_write_custody_before_the_clock() -> Result<(), UStatus> {
        use crate::platform::{StdMonotonicClock, WallClock};
        use crate::transport::spi::LoanPort;
        use crate::{InMemoryTransport, TransportId};

        struct Clock(Option<u64>);
        impl WallClock for Clock {
            fn now_ms(&self) -> Option<u64> {
                self.0
            }
        }

        for now in [Some(2_000), None] {
            for reading in [false, true] {
                let pool = ZeroCopyPool::try_new(1, 8)?;
                let a = InMemoryTransport::try_with_pool(TransportId(1), 1, pool.clone())?;
                let b = InMemoryTransport::try_with_pool_and_clocks(
                    TransportId(2),
                    1,
                    pool.clone(),
                    Arc::new(Clock(now)),
                    Arc::new(StdMonotonicClock::new()),
                )?;
                let source = if reading { &b } else { &a };
                let setup = RouteSetup::new(
                    AdmissionPath::DirectTrustedSealed,
                    RouteDirection::Bidirectional,
                    1,
                    8,
                )?;
                let route = source.prepare_loan_route(setup)?;
                let id = UuidIssuer::empty().issue(0, 1_000, 1)?;
                let attrs =
                    UAttributes::publish(id, "/10AB/1/1/8001".parse::<UUri>()?)?.with_ttl(50);
                let request = LoanRequest::new(route, &attrs, None)?;
                let token = pool.reserve(source.origin, &request, &setup, None)?;
                let (token, expected) = if reading {
                    pool.commit(source.origin, &token, None)?;
                    let (rx, _, _) = pool.receive(source.origin, route)?.ok_or(UCode::Internal)?;
                    (rx, Custody::Reading(source.origin))
                } else {
                    (token, Custody::Writing(source.origin))
                };
                let key = token.key();
                let before = b.metrics();
                let err = b.commit_slot(token, None).err().ok_or(UCode::Internal)?;
                assert_eq!(
                    err.status().canonical_code(),
                    Some(UCode::FailedPrecondition)
                );
                assert_eq!(b.metrics(), before);
                let state = lock(&pool.state);
                let slot = state.slots.first().ok_or(UCode::Internal)?;
                assert_eq!((slot.custody, slot.key), (expected, Some(key)));
            }
        }
        Ok(())
    }

    #[test]
    fn dyn_service_reports_debt_and_respects_the_budget() -> Result<(), UStatus> {
        use crate::{InMemoryTransport, TransportId, UZeroCopyByteTransport};
        let pool = ZeroCopyPool::try_new(2, 32)?;
        let bus = InMemoryTransport::try_with_pool(TransportId(97), 1, pool.clone())?;
        let transport: &dyn UZeroCopyByteTransport = &bus;
        for index in [1, 0] {
            let token = LoanToken::try_issue(index, 0)?;
            if let Some(slot) = lock(&pool.state)
                .slots
                .get_mut(usize::try_from(index).unwrap_or(usize::MAX))
            {
                slot.custody = Custody::Reading(bus.origin);
                slot.key = Some(token.key());
            }
            pool.defer_return(bus.origin, &token);
            pool.defer_return(bus.origin, &token);
        }
        assert_eq!(pool.free_slots(), 0);
        assert_eq!(pool.pending_returns(), 2);
        for (budget, completed, more_work) in [(0, 0, true), (1, 1, true), (4, 1, false)] {
            let report = transport.service(budget)?;
            assert_eq!(
                (report.completed, report.faulted, report.more_work),
                (completed, 0, more_work)
            );
        }
        assert_eq!(pool.pending_returns(), 0);
        assert_eq!(pool.free_slots(), 2);
        Ok(())
    }
}
