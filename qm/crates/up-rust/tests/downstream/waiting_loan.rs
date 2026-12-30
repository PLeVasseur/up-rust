// SPDX-License-Identifier: Apache-2.0
//! Waiting zero-copy transport with keyed waiter cleanup, delayed commit
//! receipts, and deferred return servicing.

use std::collections::{HashMap, VecDeque};
use std::future::poll_fn;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;

use up_rust::transport::spi::{self, FillRefused, LoanPort, LoanToken, TokenRefused, WaiterSlab};
use up_rust::{
    AdmissionPath, BoxFuture, CommitError, CommitReceipt, LayoutIdentity, LoanRequest, ReadLoan,
    RouteBinding, RouteDirection, RouteHandle, RouteSetup, SendFuture, ServiceReport, TransportId,
    TransportIdentity, TransportOrigin, UAttributes, UCode, UStatus, UZeroCopyByteTransport,
    WireFormatId, WriteLoan, ZeroCopyDomain, ZeroCopyPool,
};

use super::lock;

const ALIGN_ROOM: usize = 63;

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
    route: RouteHandle,
    setup: RouteSetup,
    attributes: UAttributes,
    payload_len: Option<usize>,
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

struct State {
    slot_size: usize,
    slots: Vec<Slot>,
    routes: Vec<RouteSetup>,
    bindings: HashMap<RouteHandle, RouteBinding>,
    queues: HashMap<RouteHandle, VecDeque<usize>>,
    refuse_returns: usize,
    aborts: usize,
}

impl State {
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
}

/// Pure-`up-rust` waiting `UZeroCopyByteTransport` that offers ONLY the zero-copy capability.
pub(crate) struct WaitingLoanTransport {
    id: TransportId,
    origin: TransportOrigin,
    domain: ZeroCopyDomain,
    state: Mutex<State>,
    waiting: Arc<WaiterSlab>,
    receipt_delay: usize,
}

impl WaitingLoanTransport {
    pub(crate) fn try_new(id: TransportId, pool: Arc<ZeroCopyPool>) -> Result<Self, UStatus> {
        Self::with_capacity(id, pool.slot_count(), pool.slot_size())
    }

    pub(crate) fn with_capacity(
        id: TransportId,
        slot_count: usize,
        slot_size: usize,
    ) -> Result<Self, UStatus> {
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
        Ok(Self {
            id,
            origin: TransportOrigin(u32::try_from(id.0 & 0x7FFF_FFFF).unwrap_or(1).max(1)),
            domain: ZeroCopyDomain::try_issue()?,
            state: Mutex::new(State {
                slot_size,
                slots,
                routes: Vec::new(),
                bindings: HashMap::new(),
                queues: HashMap::new(),
                refuse_returns: 0,
                aborts: 0,
            }),
            waiting: WaiterSlab::try_new(64)?,
            receipt_delay: 0,
        })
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
            RouteBinding::new(h, setup, template, format, enc, layout).map(Some)
        })
    }

    fn prepare(
        &self,
        setup: RouteSetup,
        bind: impl FnOnce(RouteHandle) -> Result<Option<RouteBinding>, UStatus>,
    ) -> Result<RouteHandle, UStatus> {
        if setup.direction() != RouteDirection::Bidirectional
            || setup.path() != AdmissionPath::DirectTrustedSealed
        {
            return Err(UCode::Unimplemented.into());
        }
        let mut state = lock(&self.state);
        if usize::try_from(setup.max_payload_len()).unwrap_or(usize::MAX) > state.slot_size {
            return Err(UCode::InvalidArgument.into());
        }
        let idx = u32::try_from(state.routes.len()).map_err(|_| UCode::ResourceExhausted)?;
        let handle = RouteHandle::new(self.origin, idx, 0);
        let mut queue = VecDeque::new();
        queue
            .try_reserve_exact(state.slots.len())
            .map_err(|_| UCode::ResourceExhausted)?;
        if let Some(binding) = bind(handle)? {
            state.bindings.insert(handle, binding);
        }
        state.routes.push(setup);
        state.queues.insert(handle, queue);
        Ok(handle)
    }

    pub(crate) fn set_refuse_returns(&self, count: usize) {
        lock(&self.state).refuse_returns = count;
    }
    pub(crate) fn aborts(&self) -> usize {
        lock(&self.state).aborts
    }
    pub(crate) fn queued(&self, route: RouteHandle) -> usize {
        lock(&self.state)
            .queues
            .get(&route)
            .map_or(0, VecDeque::len)
    }
    pub(crate) fn free_slots(&self) -> usize {
        lock(&self.state)
            .slots
            .iter()
            .filter(|s| s.state == SlotState::Free)
            .count()
    }
    pub(crate) fn pending_returns(&self) -> usize {
        lock(&self.state)
            .slots
            .iter()
            .filter(|s| s.state == SlotState::ReturnPending)
            .count()
    }
    pub(crate) fn all_free_slots_zeroed(&self) -> bool {
        lock(&self.state)
            .slots
            .iter()
            .filter(|s| s.state == SlotState::Free)
            .all(|s| s.bytes.as_ref().is_some_and(|b| b.iter().all(|&x| x == 0)))
    }
    pub(crate) fn active_waiter_count(&self) -> usize {
        self.waiting.active_count()
    }

    pub(crate) fn service_returns(&self, work_limit: usize) -> usize {
        let mut reclaimed = 0usize;
        let mut dropped = Vec::new();
        {
            let mut state = lock(&self.state);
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
            self.waiting.wake_all();
        }
        reclaimed
    }

    fn route_setup(&self, state: &State, route: RouteHandle) -> Result<RouteSetup, UStatus> {
        if route.origin() != self.origin || route.generation() != 0 {
            return Err(UCode::NotFound.into());
        }
        usize::try_from(route.index())
            .ok()
            .and_then(|idx| state.routes.get(idx).copied())
            .ok_or_else(|| UCode::NotFound.into())
    }

    fn publish(
        &self,
        token: LoanToken,
        written: Option<usize>,
        exposed: Option<&AtomicBool>,
    ) -> Result<(), CommitError> {
        let mut dropped = None;
        let outcome = {
            let mut state = lock(&self.state);
            let slot = state
                .slot_mut(&token, SlotState::Writing)
                .map_err(CommitError::not_exposed)?;
            let as_u32 = |len: Option<usize>| len.map(|n| u32::try_from(n).unwrap_or(u32::MAX));
            let route = slot.frame.as_ref().and_then(|f| {
                f.setup
                    .sizing()
                    .admits(as_u32(f.payload_len), as_u32(written))
                    .then_some(f.route)
            });
            if let Some(route) = route {
                if let Some(frame) = &mut slot.frame {
                    frame.payload_len = written;
                }
                slot.state = SlotState::Queued;
                slot.key = None;
                let idx = usize::try_from(token.slot()).unwrap_or(usize::MAX);
                if let Some(queue) = state.queues.get_mut(&route) {
                    if let Some(flag) = exposed {
                        flag.store(true, Ordering::Release);
                    }
                    queue.push_back(idx);
                    Ok(())
                } else {
                    Err(CommitError::not_exposed(UCode::NotFound.into()))
                }
            } else {
                dropped = slot.release();
                Err(CommitError::not_exposed(UCode::InvalidArgument.into()))
            }
        };
        drop(dropped);
        self.waiting.wake_all();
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

impl TransportIdentity for WaitingLoanTransport {
    fn transport_id(&self) -> TransportId {
        self.id
    }
}

struct ReturnFillBytes<'t>(&'t WaitingLoanTransport, &'t LoanToken, Arc<Vec<u8>>);
impl Drop for ReturnFillBytes<'_> {
    fn drop(&mut self) {
        if let Ok(slot) = lock(&self.0.state).slot_mut(self.1, SlotState::Filling) {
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
            let mut state = lock(&self.state);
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
            let mut state = lock(&self.state);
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
        self.waiting.wake_all();
    }

    fn read_slot(
        &self,
        token: &LoanToken,
        visit: &mut dyn FnMut(Option<&[u8]>),
    ) -> Result<(), UStatus> {
        let (bytes, range) = {
            let mut state = lock(&self.state);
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
            let mut state = lock(&self.state);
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
        self.waiting.wake_all();
        Ok(())
    }

    fn defer_return_slot(&self, token: LoanToken) {
        if let Ok(slot) = lock(&self.state).slot_mut(&token, SlotState::Reading) {
            slot.state = SlotState::ReturnPending;
        }
    }
}

impl UZeroCopyByteTransport for WaitingLoanTransport {
    fn domain(&self) -> ZeroCopyDomain {
        self.domain
    }

    fn try_reserve_loan<'a>(&'a self, request: LoanRequest<'_>) -> Result<WriteLoan<'a>, UStatus> {
        let mut state = lock(&self.state);
        let setup = self.route_setup(&state, request.route())?;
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
            route: request.route(),
            setup,
            attributes: request.attributes().clone(),
            payload_len: request.payload_len(),
        });
        Ok(spi::write_loan(self, token, &request))
    }

    fn reserve_loan<'a: 'r, 'r>(
        &'a self,
        request: LoanRequest<'r>,
    ) -> BoxFuture<'r, Result<WriteLoan<'a>, UStatus>> {
        Box::pin(async move {
            let mut guard = self.waiting.waiter();
            poll_fn(|cx| {
                guard.arm(cx.waker())?;
                match self.try_reserve_loan(request.clone()) {
                    Ok(loan) => Poll::Ready(Ok(loan)),
                    Err(e) if e.canonical_code() == Some(UCode::ResourceExhausted) => Poll::Pending,
                    Err(e) => Poll::Ready(Err(e)),
                }
            })
            .await
        })
    }

    fn receive_loan(&self, route: RouteHandle) -> BoxFuture<'_, Result<ReadLoan<'_>, UStatus>> {
        Box::pin(async move {
            let mut guard = self.waiting.waiter();
            let (token, attrs, len) = poll_fn(|cx| {
                guard.arm(cx.waker())?;
                let mut state = lock(&self.state);
                if let Err(e) = self.route_setup(&state, route) {
                    return Poll::Ready(Err(e));
                }
                let Some(idx) = state.queues.get_mut(&route).and_then(VecDeque::pop_front) else {
                    return Poll::Pending;
                };
                let Some(slot) = state.slots.get_mut(idx) else {
                    return Poll::Ready(Err(UCode::Internal.into()));
                };
                let Some(frame) = slot.frame.as_ref() else {
                    return Poll::Ready(Err(UCode::Internal.into()));
                };
                let token = match LoanToken::try_issue(
                    u32::try_from(idx).unwrap_or(u32::MAX),
                    slot.generation,
                ) {
                    Ok(t) => t,
                    Err(e) => return Poll::Ready(Err(e)),
                };
                slot.state = SlotState::Reading;
                slot.key = Some(token.key());
                Poll::Ready(Ok((token, frame.attributes.clone(), frame.payload_len)))
            })
            .await?;
            spi::read_loan(self, token, attrs, len)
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
        let state = lock(&self.state);
        let setup = self.route_setup(&state, binding.handle())?;
        if setup != binding.setup() || state.bindings.get(&binding.handle()) != Some(binding) {
            return Err(UCode::InvalidArgument.into());
        }
        Ok(())
    }
}
