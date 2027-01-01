// SPDX-License-Identifier: Apache-2.0
//! Test-only zero-copy transport supporting non-blocking and waiting reservations,
//! shared-pool same-domain adoption, route closing with generation bump, typed bindings,
//! delayed commit receipts, and deferred return servicing.

use std::collections::{BTreeMap, VecDeque};
use std::future::poll_fn;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

use up_rust::transport::spi::{self, FillRefused, LoanPort, LoanToken, TokenRefused};
use up_rust::{
    AdmissionPath, BoxFuture, CommitError, CommitReceipt, LayoutIdentity, LoanRequest,
    PayloadSizing, ReadLoan, RouteBinding, RouteDirection, RouteHandle, RouteSetup, RxLoanPoll,
    SendFuture, ServiceReport, TransportId, TransportIdentity, TransportOrigin, UAttributes, UCode,
    UStatus, UZeroCopyByteTransport, WireFormatId, WriteLoan, ZeroCopyDomain,
};

use super::lock;

const ALIGN_ROOM: usize = 4095;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotState {
    Free,
    Writing,
    Filling,
    Queued,
    Reading,
    ReturnPending,
}

struct Frame {
    owner: TransportOrigin,
    route: RouteHandle,
    setup: RouteSetup,
    attributes: UAttributes,
    payload_len: Option<usize>,
    typed: Option<Arc<RouteBinding>>,
}

struct Slot {
    generation: u64,
    state: SlotState,
    key: Option<u64>,
    offset: usize,
    frame: Option<Frame>,
    bytes: Option<Arc<Vec<u8>>>,
}

impl Slot {
    fn release(&mut self) -> Option<Frame> {
        self.key = None;
        let frame = self.frame.take();
        if let Some(bytes) = &mut self.bytes {
            match Arc::get_mut(bytes) {
                Some(buf) => buf.fill(0),
                None => *bytes = Arc::new(vec![0; bytes.len()]),
            }
        }
        self.generation = self.generation.saturating_add(1);
        self.state = SlotState::Free;
        frame
    }
}

struct RouteSlot {
    generation: u32,
    open: bool,
    setup: RouteSetup,
    binding: Option<Arc<RouteBinding>>,
    queue: VecDeque<usize>,
}

struct PoolState {
    slot_size: usize,
    slots: Vec<Slot>,
    routes: BTreeMap<TransportOrigin, Vec<RouteSlot>>,
    refuse_returns: usize,
    aborts: usize,
    wakers: Vec<Waker>,
}

impl PoolState {
    fn slot_mut(&mut self, token: &LoanToken, expected: SlotState) -> Result<&mut Slot, UStatus> {
        usize::try_from(token.slot())
            .ok()
            .and_then(|idx| self.slots.get_mut(idx))
            .filter(|s| {
                s.key == Some(token.key())
                    && s.generation == token.generation()
                    && s.state == expected
            })
            .ok_or_else(|| UStatus::from(UCode::FailedPrecondition))
    }

    fn route_slot(&self, route: RouteHandle) -> Result<&RouteSlot, UStatus> {
        let list = self.routes.get(&route.origin()).ok_or(UCode::NotFound)?;
        let slot = usize::try_from(route.index())
            .ok()
            .and_then(|idx| list.get(idx))
            .ok_or(UCode::NotFound)?;
        if !slot.open || slot.generation != route.generation() {
            return Err(UCode::NotFound.into());
        }
        Ok(slot)
    }

    fn route_slot_mut(&mut self, route: RouteHandle) -> Result<&mut RouteSlot, UStatus> {
        let list = self
            .routes
            .get_mut(&route.origin())
            .ok_or(UCode::NotFound)?;
        let slot = usize::try_from(route.index())
            .ok()
            .and_then(|idx| list.get_mut(idx))
            .ok_or(UCode::NotFound)?;
        if !slot.open || slot.generation != route.generation() {
            return Err(UCode::NotFound.into());
        }
        Ok(slot)
    }

    fn take_wakers(&mut self) -> Vec<Waker> {
        std::mem::take(&mut self.wakers)
    }
}

/// Shared zero-copy slot backing for test transports within one [`ZeroCopyDomain`].
pub(crate) struct TestPool {
    domain: ZeroCopyDomain,
    state: Mutex<PoolState>,
}

impl TestPool {
    pub(crate) fn try_new(slot_count: usize, slot_size: usize) -> Result<Arc<Self>, UStatus> {
        let stride = slot_size.saturating_add(ALIGN_ROOM);
        let slots = (0..slot_count)
            .map(|_| Slot {
                generation: 0,
                state: SlotState::Free,
                key: None,
                offset: 0,
                frame: None,
                bytes: Some(Arc::new(vec![0; stride])),
            })
            .collect();
        Ok(Arc::new(Self {
            domain: ZeroCopyDomain::try_issue()?,
            state: Mutex::new(PoolState {
                slot_size,
                slots,
                routes: BTreeMap::new(),
                refuse_returns: 0,
                aborts: 0,
                wakers: Vec::new(),
            }),
        }))
    }

    pub(crate) fn free_slots(&self) -> usize {
        lock(&self.state)
            .slots
            .iter()
            .filter(|s| s.state == SlotState::Free)
            .count()
    }

    pub(crate) fn slot_count(&self) -> usize {
        lock(&self.state).slots.len()
    }

    fn wake_all(&self) {
        let wakers = lock(&self.state).take_wakers();
        for waker in wakers {
            waker.wake();
        }
    }
}

/// Pure-`up-rust` test `UZeroCopyByteTransport` that offers ONLY the zero-copy capability.
pub(crate) struct WaitingLoanTransport {
    id: TransportId,
    origin: TransportOrigin,
    pool: Arc<TestPool>,
    wait_on_empty: bool,
    receipt_delay: usize,
}

impl WaitingLoanTransport {
    pub(crate) fn with_capacity(
        id: TransportId,
        slot_count: usize,
        slot_size: usize,
    ) -> Result<Self, UStatus> {
        let pool = TestPool::try_new(slot_count, slot_size)?;
        Ok(Self::with_pool(id, pool, true))
    }

    pub(crate) fn non_blocking(id: TransportId, pool: Arc<TestPool>) -> Self {
        Self::with_pool(id, pool, false)
    }

    pub(crate) fn with_pool(id: TransportId, pool: Arc<TestPool>, wait_on_empty: bool) -> Self {
        Self {
            id,
            origin: TransportOrigin(u32::try_from(id.0 & 0x7FFF_FFFF).unwrap_or(1).max(1)),
            pool,
            wait_on_empty,
            receipt_delay: 0,
        }
    }

    pub(crate) fn pool(&self) -> &TestPool {
        &self.pool
    }

    pub(crate) fn delay_receipts(&mut self, polls: usize) {
        self.receipt_delay = polls;
    }

    pub(crate) fn prepare_route(&self, setup: RouteSetup) -> Result<RouteHandle, UStatus> {
        self.prepare(setup, |_| Ok(None))
    }

    pub(crate) fn prepare_typed_route(
        &self,
        setup: RouteSetup,
        template: &UAttributes,
        format: WireFormatId,
        layout: LayoutIdentity,
    ) -> Result<RouteHandle, UStatus> {
        let enc = template.encoding().ok_or(UCode::InvalidArgument)?;
        self.prepare(setup, |h| {
            RouteBinding::new(h, setup, template, format, enc, layout).map(|b| Some(Arc::new(b)))
        })
    }

    fn prepare(
        &self,
        setup: RouteSetup,
        bind: impl FnOnce(RouteHandle) -> Result<Option<Arc<RouteBinding>>, UStatus>,
    ) -> Result<RouteHandle, UStatus> {
        if setup.direction() != RouteDirection::Bidirectional
            || setup.path() != AdmissionPath::DirectTrustedSealed
        {
            return Err(UCode::Unimplemented.into());
        }
        let mut state = lock(&self.pool.state);
        if usize::try_from(setup.max_payload_len()).unwrap_or(usize::MAX) > state.slot_size {
            return Err(UCode::InvalidArgument.into());
        }
        let list = state.routes.entry(self.origin).or_default();
        if let Some((idx, slot)) = list.iter_mut().enumerate().find(|(_, s)| !s.open) {
            let next_gen = slot
                .generation
                .checked_add(1)
                .ok_or(UCode::ResourceExhausted)?;
            let handle = RouteHandle::new(
                self.origin,
                u32::try_from(idx).map_err(|_| UCode::ResourceExhausted)?,
                next_gen,
            );
            let binding = bind(handle)?;
            slot.generation = next_gen;
            slot.open = true;
            slot.setup = setup;
            slot.binding = binding;
            slot.queue.clear();
            return Ok(handle);
        }
        let idx = u32::try_from(list.len()).map_err(|_| UCode::ResourceExhausted)?;
        let handle = RouteHandle::new(self.origin, idx, 0);
        let binding = bind(handle)?;
        list.push(RouteSlot {
            generation: 0,
            open: true,
            setup,
            binding,
            queue: VecDeque::new(),
        });
        Ok(handle)
    }

    pub(crate) fn close_route(&self, route: RouteHandle) -> Result<(), UStatus> {
        if route.origin() != self.origin {
            return Err(UCode::NotFound.into());
        }
        let mut state = lock(&self.pool.state);
        let has_in_flight = state.slots.iter().any(|s| {
            s.state != SlotState::Free
                && s.frame
                    .as_ref()
                    .is_some_and(|f| f.owner == self.origin && f.route == route)
        });
        let slot = state.route_slot_mut(route)?;
        if has_in_flight || !slot.queue.is_empty() {
            return Err(UCode::FailedPrecondition.into());
        }
        slot.open = false;
        slot.binding = None;
        Ok(())
    }

    pub(crate) fn set_refuse_returns(&self, count: usize) {
        lock(&self.pool.state).refuse_returns = count;
    }

    pub(crate) fn aborts(&self) -> usize {
        lock(&self.pool.state).aborts
    }

    pub(crate) fn queued(&self, route: RouteHandle) -> usize {
        lock(&self.pool.state)
            .route_slot(route)
            .map_or(0, |slot| slot.queue.len())
    }

    pub(crate) fn free_slots(&self) -> usize {
        self.pool.free_slots()
    }

    pub(crate) fn pending_returns(&self) -> usize {
        lock(&self.pool.state)
            .slots
            .iter()
            .filter(|s| s.state == SlotState::ReturnPending)
            .count()
    }

    pub(crate) fn service_returns(&self, work_limit: usize) -> usize {
        let mut reclaimed = 0usize;
        let mut dropped = Vec::new();
        {
            let mut state = lock(&self.pool.state);
            for slot in &mut state.slots {
                if reclaimed >= work_limit {
                    break;
                }
                if slot.state == SlotState::ReturnPending {
                    dropped.extend(slot.release());
                    reclaimed = reclaimed.saturating_add(1);
                }
            }
        }
        drop(dropped);
        if reclaimed > 0 {
            self.pool.wake_all();
        }
        reclaimed
    }

    fn publish(
        &self,
        token: LoanToken,
        written: Option<usize>,
        exposed: Option<&AtomicBool>,
    ) -> Result<(), CommitError> {
        let mut dropped = None;
        let outcome = {
            let mut state = lock(&self.pool.state);
            let slot = state
                .slot_mut(&token, SlotState::Writing)
                .map_err(CommitError::not_exposed)?;
            let as_u32 = |len: Option<usize>| len.map(|n| u32::try_from(n).unwrap_or(u32::MAX));
            let route = slot.frame.as_ref().and_then(|f| {
                (f.owner == self.origin
                    && f.setup
                        .sizing()
                        .admits(as_u32(f.payload_len), as_u32(written)))
                .then_some(f.route)
            });
            if let Some(route) = route {
                if let Some(frame) = &mut slot.frame {
                    frame.payload_len = written;
                }
                slot.state = SlotState::Queued;
                slot.key = None;
                let idx = usize::try_from(token.slot()).unwrap_or(usize::MAX);
                if let Ok(rslot) = state.route_slot_mut(route) {
                    if let Some(flag) = exposed {
                        flag.store(true, Ordering::Release);
                    }
                    rslot.queue.push_back(idx);
                    Ok(())
                } else {
                    if let Some(s) = state.slots.get_mut(idx) {
                        dropped = s.release();
                    }
                    Err(CommitError::not_exposed(UCode::NotFound.into()))
                }
            } else {
                dropped = slot.release();
                Err(CommitError::not_exposed(UCode::InvalidArgument.into()))
            }
        };
        drop(dropped);
        self.pool.wake_all();
        outcome
    }

    fn commit_with<'a, B: Deref<Target = Self> + Send + 'a>(
        bus: B,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'a>, CommitError> {
        let delay = bus.receipt_delay;
        if delay == 0 {
            bus.publish(token, written, None)?;
            return Ok(CommitReceipt::Ready);
        }
        let mut grant = PendingGrant {
            bus,
            token: Some(token),
        };
        let witness = Arc::new(AtomicBool::new(false));
        let issued = witness.clone();
        Ok(CommitReceipt::Pending(SendFuture::new(
            Box::pin(async move {
                super::Yield(delay).await;
                let token = grant
                    .token
                    .take()
                    .ok_or_else(|| CommitError::not_exposed(UCode::Internal.into()))?;
                grant.bus.publish(token, written, Some(&issued))?;
                super::Yield(delay).await;
                Ok(())
            }),
            witness,
        )))
    }
}

impl Drop for WaitingLoanTransport {
    fn drop(&mut self) {
        let mut dropped = Vec::new();
        {
            let mut state = lock(&self.pool.state);
            if let Some(routes) = state.routes.remove(&self.origin) {
                for rslot in routes {
                    for idx in rslot.queue {
                        if let Some(slot) = state.slots.get_mut(idx)
                            && slot.state == SlotState::Queued
                        {
                            dropped.extend(slot.release());
                        }
                    }
                }
            }
        }
        drop(dropped);
        self.pool.wake_all();
    }
}

impl TransportIdentity for WaitingLoanTransport {
    fn transport_id(&self) -> TransportId {
        self.id
    }
}

struct ReturnFillBytes<'t>(&'t WaitingLoanTransport, &'t LoanToken, Arc<Vec<u8>>);
impl Drop for ReturnFillBytes<'_> {
    fn drop(&mut self) {
        if let Ok(slot) = lock(&self.0.pool.state).slot_mut(self.1, SlotState::Filling) {
            slot.bytes = Some(std::mem::take(&mut self.2));
            slot.state = SlotState::Writing;
        }
    }
}

struct PendingGrant<B: Deref<Target = WaitingLoanTransport>> {
    bus: B,
    token: Option<LoanToken>,
}
impl<B: Deref<Target = WaitingLoanTransport>> Drop for PendingGrant<B> {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            self.bus.abort_slot(token);
        }
    }
}

impl LoanPort for WaitingLoanTransport {
    fn fill_slot(
        &self,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut [u8]),
    ) -> Result<(), FillRefused> {
        let (bytes, range) = {
            let mut state = lock(&self.pool.state);
            let slot = state
                .slot_mut(token, SlotState::Writing)
                .map_err(FillRefused::Status)?;
            let len = slot.frame.as_ref().and_then(|f| f.payload_len).unwrap_or(0);
            let end = slot.offset.saturating_add(len);
            let bytes = slot
                .bytes
                .take()
                .ok_or_else(|| FillRefused::Status(UCode::FailedPrecondition.into()))?;
            slot.state = SlotState::Filling;
            (bytes, slot.offset..end)
        };
        let mut guard = ReturnFillBytes(self, token, bytes);
        match Arc::get_mut(&mut guard.2).and_then(|b| b.get_mut(range)) {
            Some(slice) => {
                fill(slice);
                Ok(())
            }
            None => Err(FillRefused::Status(UCode::Internal.into())),
        }
    }

    fn fill_slot_uninit(
        &self,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut dyn spi::ByteSink) -> bool,
    ) -> Result<usize, FillRefused> {
        let (bytes, range) = {
            let mut state = lock(&self.pool.state);
            let slot = state
                .slot_mut(token, SlotState::Writing)
                .map_err(FillRefused::Status)?;
            let len = slot.frame.as_ref().and_then(|f| f.payload_len).unwrap_or(0);
            let end = slot.offset.saturating_add(len);
            let bytes = slot
                .bytes
                .take()
                .ok_or_else(|| FillRefused::Status(UCode::FailedPrecondition.into()))?;
            slot.state = SlotState::Filling;
            (bytes, slot.offset..end)
        };
        let mut guard = ReturnFillBytes(self, token, bytes);
        match Arc::get_mut(&mut guard.2).and_then(|b| b.get_mut(range)) {
            Some(slice) => {
                up_rust::UninitWriteCursor::initialize_initialized(slice, &mut |cur| fill(cur))
                    .ok_or_else(|| FillRefused::Status(UCode::InvalidArgument.into()))
            }
            None => Err(FillRefused::Status(UCode::Internal.into())),
        }
    }

    fn commit_slot(
        &self,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'_>, CommitError> {
        Self::commit_with(self, token, written)
    }

    fn commit_slot_owned(
        self: Arc<Self>,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'static>, CommitError> {
        Self::commit_with(self, token, written)
    }

    fn abort_slot(&self, token: LoanToken) {
        let dropped = {
            let mut state = lock(&self.pool.state);
            let frame = state
                .slot_mut(&token, SlotState::Writing)
                .ok()
                .and_then(Slot::release);
            if frame.is_some() {
                state.aborts = state.aborts.saturating_add(1);
            }
            frame
        };
        drop(dropped);
        self.pool.wake_all();
    }

    fn read_slot(
        &self,
        token: &LoanToken,
        visit: &mut dyn FnMut(Option<&[u8]>),
    ) -> Result<(), UStatus> {
        let (bytes, range) = {
            let mut state = lock(&self.pool.state);
            let slot = state.slot_mut(token, SlotState::Reading)?;
            let range = slot
                .frame
                .as_ref()
                .and_then(|f| f.payload_len)
                .map(|len| slot.offset..slot.offset.saturating_add(len));
            let bytes = slot.bytes.clone().ok_or(UCode::Internal)?;
            (bytes, range)
        };
        visit(range.and_then(|r| bytes.get(r)));
        Ok(())
    }

    fn return_slot(&self, token: LoanToken) -> Result<(), TokenRefused> {
        let dropped = {
            let mut state = lock(&self.pool.state);
            if state.refuse_returns > 0 {
                state.refuse_returns -= 1;
                return Err(TokenRefused {
                    status: UCode::Unavailable.into(),
                    token: Some(token),
                });
            }
            match state.slot_mut(&token, SlotState::Reading) {
                Ok(slot) => slot.release(),
                Err(status) => {
                    return Err(TokenRefused {
                        status,
                        token: Some(token),
                    });
                }
            }
        };
        drop(dropped);
        self.pool.wake_all();
        Ok(())
    }

    fn defer_return_slot(&self, token: LoanToken) {
        if let Ok(slot) = lock(&self.pool.state).slot_mut(&token, SlotState::Reading) {
            slot.state = SlotState::ReturnPending;
        }
    }

    fn adopt_slot(
        &self,
        domain: ZeroCopyDomain,
        token: LoanToken,
        route: RouteHandle,
    ) -> Result<(), TokenRefused> {
        if domain != self.pool.domain {
            return Err(TokenRefused {
                status: UCode::FailedPrecondition.into(),
                token: Some(token),
            });
        }
        let mut state = lock(&self.pool.state);
        if route.origin() != self.origin {
            return Err(TokenRefused {
                status: UCode::NotFound.into(),
                token: Some(token),
            });
        }
        let (target_setup, target_binding) = match state.route_slot(route) {
            Ok(rslot) => (rslot.setup, rslot.binding.clone()),
            Err(status) => {
                return Err(TokenRefused {
                    status,
                    token: Some(token),
                });
            }
        };
        let slot = match state.slot_mut(&token, SlotState::Reading) {
            Ok(slot) => slot,
            Err(status) => {
                return Err(TokenRefused {
                    status,
                    token: Some(token),
                });
            }
        };
        let Some(frame) = slot.frame.as_ref() else {
            return Err(TokenRefused {
                status: UCode::Internal.into(),
                token: Some(token),
            });
        };
        let max_len = usize::try_from(target_setup.max_payload_len()).unwrap_or(usize::MAX);
        let fits_len = match target_setup.sizing() {
            PayloadSizing::Bounded => frame.payload_len.is_none_or(|len| len <= max_len),
            PayloadSizing::Fixed => frame.payload_len == Some(max_len),
        };
        let typed_ok = match (&frame.typed, &target_binding) {
            (Some(src_b), Some(dst_b)) => {
                src_b.format() == dst_b.format()
                    && src_b.encoding() == dst_b.encoding()
                    && src_b.layout() == dst_b.layout()
                    && dst_b.matches_header(&frame.attributes)
            }
            (None, None) => true,
            _ => false,
        };
        if !fits_len || !typed_ok {
            return Err(TokenRefused {
                status: UCode::FailedPrecondition.into(),
                token: Some(token),
            });
        }
        if let Some(frame) = &mut slot.frame {
            frame.owner = self.origin;
            frame.route = route;
            frame.setup = target_setup;
            frame.typed = target_binding;
        }
        slot.state = SlotState::Queued;
        slot.key = None;
        let idx = usize::try_from(token.slot()).unwrap_or(usize::MAX);
        if let Ok(rslot) = state.route_slot_mut(route) {
            rslot.queue.push_back(idx);
        }
        drop(state);
        self.pool.wake_all();
        Ok(())
    }
}

impl UZeroCopyByteTransport for WaitingLoanTransport {
    fn domain(&self) -> ZeroCopyDomain {
        self.pool.domain
    }

    fn try_reserve_loan<'a>(&'a self, request: LoanRequest<'_>) -> Result<WriteLoan<'a>, UStatus> {
        if request.route().origin() != self.origin {
            return Err(UCode::NotFound.into());
        }
        let mut state = lock(&self.pool.state);
        let (setup, binding) = {
            let rslot = state.route_slot(request.route())?;
            (rslot.setup, rslot.binding.clone())
        };
        let longest = usize::try_from(setup.max_payload_len()).unwrap_or(usize::MAX);
        if request.payload_len().is_some_and(|len| len > longest) {
            return Err(UCode::InvalidArgument.into());
        }
        let align = usize::try_from(setup.align()).unwrap_or(usize::MAX);
        let (slot, idx) = state
            .slots
            .iter_mut()
            .zip(0_u32..)
            .find(|(s, _)| s.state == SlotState::Free)
            .ok_or(UCode::ResourceExhausted)?;
        let offset = slot
            .bytes
            .as_ref()
            .map_or(usize::MAX, |b| b.as_ptr().align_offset(align));
        if offset > ALIGN_ROOM {
            return Err(UCode::Internal.into());
        }
        let token = LoanToken::try_issue(idx, slot.generation)?;
        slot.state = SlotState::Writing;
        slot.key = Some(token.key());
        slot.offset = offset;
        slot.frame = Some(Frame {
            owner: self.origin,
            route: request.route(),
            setup,
            attributes: request.attributes().clone(),
            payload_len: request.payload_len(),
            typed: binding,
        });
        Ok(spi::write_loan(self, token, &request))
    }

    fn reserve_loan<'a: 'r, 'r>(
        &'a self,
        request: LoanRequest<'r>,
    ) -> BoxFuture<'r, Result<WriteLoan<'a>, UStatus>> {
        Box::pin(async move {
            poll_fn(|cx| match self.try_reserve_loan(request.clone()) {
                Ok(loan) => Poll::Ready(Ok(loan)),
                Err(e)
                    if self.wait_on_empty
                        && e.canonical_code() == Some(UCode::ResourceExhausted) =>
                {
                    lock(&self.pool.state).wakers.push(cx.waker().clone());
                    Poll::Pending
                }
                Err(e) => Poll::Ready(Err(e)),
            })
            .await
        })
    }

    fn try_receive_loan(&self, route: RouteHandle) -> Result<RxLoanPoll<'_>, UStatus> {
        if route.origin() != self.origin {
            return Err(UCode::NotFound.into());
        }
        let popped = {
            let mut state = lock(&self.pool.state);
            let Some(idx) = state.route_slot_mut(route)?.queue.pop_front() else {
                return Ok(RxLoanPoll::Empty);
            };
            let Some(slot) = state.slots.get_mut(idx) else {
                return Err(UCode::Internal.into());
            };
            let Some(frame) = slot.frame.as_ref() else {
                return Err(UCode::Internal.into());
            };
            let token =
                LoanToken::try_issue(u32::try_from(idx).unwrap_or(u32::MAX), slot.generation)?;
            slot.state = SlotState::Reading;
            slot.key = Some(token.key());
            (token, frame.attributes.clone(), frame.payload_len)
        };
        Ok(RxLoanPoll::Frame(spi::read_loan(
            self, popped.0, popped.1, popped.2,
        )?))
    }

    fn receive_loan(&self, route: RouteHandle) -> BoxFuture<'_, Result<ReadLoan<'_>, UStatus>> {
        Box::pin(async move {
            poll_fn(|cx| match self.try_receive_loan(route) {
                Ok(RxLoanPoll::Frame(loan)) => Poll::Ready(Ok(loan)),
                Ok(RxLoanPoll::Empty) if self.wait_on_empty => {
                    lock(&self.pool.state).wakers.push(cx.waker().clone());
                    Poll::Pending
                }
                Ok(RxLoanPoll::Empty) => Poll::Ready(Err(UCode::Unavailable.into())),
                Ok(RxLoanPoll::WorkLimit) => Poll::Pending,
                Err(e) => Poll::Ready(Err(e)),
            })
            .await
        })
    }

    fn service(&self, work_limit: u32) -> Result<ServiceReport, UStatus> {
        let completed = self.service_returns(usize::try_from(work_limit).unwrap_or(usize::MAX));
        Ok(ServiceReport {
            completed: u32::try_from(completed).unwrap_or(u32::MAX),
            faulted: 0,
            more_work: self.pending_returns() != 0,
        })
    }

    fn validate_binding(&self, binding: &RouteBinding) -> Result<(), UStatus> {
        if binding.handle().origin() != self.origin {
            return Err(UCode::NotFound.into());
        }
        let state = lock(&self.pool.state);
        let rslot = state.route_slot(binding.handle())?;
        let dir_ok = (!binding.direction().allows_send() || rslot.setup.direction().allows_send())
            && (!binding.direction().allows_receive() || rslot.setup.direction().allows_receive());
        let same_contract = rslot.binding.as_ref().is_some_and(|live| {
            live.format() == binding.format()
                && live.encoding() == binding.encoding()
                && live.kind() == binding.kind()
                && live.source() == binding.source()
                && live.sink() == binding.sink()
                && live.layout() == binding.layout()
                && live.setup().path() == binding.setup().path()
                && live.setup().sizing() == binding.setup().sizing()
                && live.setup().max_payload_len() == binding.setup().max_payload_len()
                && live.setup().align() >= binding.setup().align()
        });
        if !dir_ok || !same_contract {
            return Err(UCode::InvalidArgument.into());
        }
        Ok(())
    }
}
