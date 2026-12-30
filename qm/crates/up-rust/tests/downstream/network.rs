// SPDX-License-Identifier: Apache-2.0
//! Example transport supporting classic and owned sends, with injectable link faults.
//! Classic sends drive callbacks inline. The fixture makes no physical-copy claims.

use std::collections::{HashMap, VecDeque};
use std::future::poll_fn;
use std::sync::{Arc, Mutex};
use std::task::Poll;

use up_rust::transport::spi::{self, ReservationPort, ReservationTicket};
use up_rust::{
    BoxFuture, Exposure, ListenerGuard, LocalAuthority, MessageFilter, OwnedFrame,
    OwnedReservation, OwnedRouteConfig, OwnedSendError, RouteHandle, TransportId,
    TransportIdentity, TransportOrigin, UCode, UListener, UMessage, UOwnedTransport, UStatus,
    UTransport, UUri,
};

use super::lock;

/// What happens to the next commit.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Link {
    #[default]
    Up,
    /// Refused before anything was sent.
    Down,
    /// Sent, but the acknowledgement was lost.
    AckLost,
    /// Queued, with acknowledgement pending until the next poll.
    DelayedAck,
}

use up_rust::transport::spi::WaiterSlab;

struct State {
    link: Link,
    route: Option<OwnedRouteConfig>,
    open: HashMap<u64, u64>,
    reserved_bytes: u64,
    frames: VecDeque<OwnedFrame>,
}

impl Default for State {
    fn default() -> Self {
        State {
            link: Link::Up,
            route: None,
            open: HashMap::new(),
            reserved_bytes: 0,
            frames: VecDeque::new(),
        }
    }
}

pub(crate) struct NetworkTransport {
    id: TransportId,
    authority: LocalAuthority,
    state: Mutex<State>,
    waiting: Arc<WaiterSlab>,
    owner: Arc<spi::ServiceOwner>,
}

const ROUTE: RouteHandle = RouteHandle::new(TransportOrigin(77), 0, 0);

impl NetworkTransport {
    pub(crate) fn new(id: TransportId, authority: LocalAuthority) -> Result<Self, UStatus> {
        Self::with_depth(id, authority, 64)
    }
    pub(crate) fn with_depth(
        id: TransportId,
        authority: LocalAuthority,
        depth: usize,
    ) -> Result<Self, UStatus> {
        Ok(NetworkTransport {
            id,
            authority,
            state: Mutex::default(),
            waiting: WaiterSlab::try_new(1024)?,
            owner: spi::ServiceOwner::try_new(depth, 1024, 1024)?,
        })
    }

    pub(crate) fn set_link(&self, link: Link) {
        lock(&self.state).link = link;
    }

    /// The one owned route of this transport.
    pub(crate) fn prepare_owned_route(&self, config: OwnedRouteConfig) -> RouteHandle {
        lock(&self.state).route = Some(config);
        ROUTE
    }

    pub(crate) fn open_reservations(&self) -> usize {
        lock(&self.state).open.len()
    }

    pub(crate) fn reserved_bytes(&self) -> u64 {
        lock(&self.state).reserved_bytes
    }

    pub(crate) fn queued_frames(&self) -> usize {
        lock(&self.state).frames.len()
    }

    pub(crate) fn active_waiter_count(&self) -> usize {
        self.waiting.active_count()
    }

    fn wake(&self) {
        self.waiting.wake_all();
    }
}

impl TransportIdentity for NetworkTransport {
    fn transport_id(&self) -> TransportId {
        self.id
    }
}

impl NetworkTransport {
    // Capture the receiver itself. An owned send can hold the last transport
    // reference even when the listener keeps only a weak reference back to it.
    fn publish<'a>(
        sender: impl std::ops::Deref<Target = Self> + Send + 'a,
        message: UMessage,
    ) -> up_rust::SendFuture<'a> {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = flag.clone();
        up_rust::SendFuture::new(
            Box::pin(async move {
                sender
                    .owner
                    .publish(&sender.authority, message, &observed)
                    .map_err(up_rust::CommitError::not_exposed)?
                    .await
                    .map_err(up_rust::CommitError::not_exposed)
            }),
            flag,
        )
    }
}
impl UTransport for NetworkTransport {
    fn send(&self, message: UMessage) -> up_rust::SendFuture<'_> {
        Self::publish(self, message)
    }
    fn send_owned(self: Arc<Self>, message: UMessage) -> up_rust::SendFuture<'static> {
        Self::publish(self, message)
    }
    fn receive<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
    ) -> BoxFuture<'a, Result<UMessage, UStatus>> {
        Box::pin(async move {
            self.owner
                .receive(&self.authority, &MessageFilter::new(source, sink)?)
        })
    }
    fn register_listener<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
        listener: Arc<dyn UListener>,
    ) -> BoxFuture<'a, Result<ListenerGuard, UStatus>> {
        Box::pin(async move {
            self.owner
                .attach(&self.authority, MessageFilter::new(source, sink)?, listener)
                .map(|(_, guard)| guard)
        })
    }
}

impl ReservationPort for NetworkTransport {
    fn commit_reserved(
        &self,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<up_rust::CommitReceipt<'_>, OwnedSendError> {
        self.commit_reserved_now(ticket, frame)
    }
    fn commit_reserved_owned(
        self: std::sync::Arc<Self>,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<up_rust::CommitReceipt<'static>, OwnedSendError> {
        self.commit_reserved_now(ticket, frame)
    }

    fn abort_reserved(&self, ticket: ReservationTicket) {
        {
            let mut state = lock(&self.state);
            if let Some(bytes) = state.open.remove(&ticket.key()) {
                state.reserved_bytes = state.reserved_bytes.saturating_sub(bytes);
            }
        }
        self.wake();
    }
}

impl UOwnedTransport for NetworkTransport {
    fn reserve_owned(
        &self,
        route: RouteHandle,
        payload_len: Option<usize>,
    ) -> BoxFuture<'_, Result<OwnedReservation<'_>, UStatus>> {
        Box::pin(async move {
            let mut guard = self.waiting.waiter();
            poll_fn(|context| {
                guard.arm(context.waker())?;
                let mut state = lock(&self.state);
                let config = state.route.as_ref().filter(|_| route == ROUTE);
                let Some(budget) = config.map(OwnedRouteConfig::budget) else {
                    return Poll::Ready(Err(UStatus::fail(UCode::NotFound, "no such route")));
                };
                if payload_len.is_some_and(|len| len > budget.max_payload_bytes() as usize) {
                    let status = UStatus::fail(UCode::InvalidArgument, "payload too long");
                    return Poll::Ready(Err(status));
                }
                let req_bytes = payload_len
                    .map(|len| u64::try_from(len).unwrap_or(u64::MAX))
                    .unwrap_or(0);
                let next_bytes = state.reserved_bytes.checked_add(req_bytes);
                if state.open.len() >= budget.sender_limit() as usize
                    || next_bytes.is_none_or(|b| b > budget.sender_backing_bytes())
                {
                    return Poll::Pending;
                }
                let ticket = match ReservationTicket::try_issue(payload_len) {
                    Ok(ticket) => ticket,
                    Err(status) => return Poll::Ready(Err(status)),
                };
                state.open.insert(ticket.key(), req_bytes);
                state.reserved_bytes = state.reserved_bytes.saturating_add(req_bytes);
                Poll::Ready(Ok(spi::owned_reservation(self, ticket)))
            })
            .await
        })
    }

    fn receive_owned(&self, route: RouteHandle) -> BoxFuture<'_, Result<OwnedFrame, UStatus>> {
        Box::pin(async move {
            if route != ROUTE {
                return Err(UStatus::fail(UCode::NotFound, "no such route"));
            }
            let mut guard = self.waiting.waiter();
            poll_fn(|context| {
                guard.arm(context.waker())?;
                let mut state = lock(&self.state);
                match state.frames.pop_front() {
                    Some(frame) => Poll::Ready(Ok(frame)),
                    None => Poll::Pending,
                }
            })
            .await
        })
    }
}

impl NetworkTransport {
    fn commit_reserved_now(
        &self,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<up_rust::CommitReceipt<'static>, OwnedSendError> {
        let refused = |code: UCode, message: &str| UStatus::fail(code, message);
        let mut state = lock(&self.state);
        let Some(bytes) = state.open.remove(&ticket.key()) else {
            drop(state);
            let status = refused(UCode::FailedPrecondition, "unknown ticket");
            return Err(OwnedSendError::not_exposed(status, frame));
        };
        state.reserved_bytes = state.reserved_bytes.saturating_sub(bytes);
        let result = match state.link {
            Link::Up => {
                state.frames.push_back(frame);
                Ok(up_rust::CommitReceipt::Ready)
            }
            Link::DelayedAck => {
                state.frames.push_back(frame);
                Ok(up_rust::CommitReceipt::Pending(up_rust::SendFuture::new(
                    Box::pin(async {
                        super::Yield(1).await;
                        Ok(())
                    }),
                    Arc::new(std::sync::atomic::AtomicBool::new(true)),
                )))
            }
            Link::Down => {
                let status = refused(UCode::Unavailable, "link down");
                Err(OwnedSendError::not_exposed(status, frame))
            }
            Link::AckLost => Err(OwnedSendError::new(
                refused(UCode::Unknown, "acknowledgement lost"),
                Exposure::Uncertain,
                frame,
            )),
        };
        drop(state);
        self.wake();
        result
    }
}
