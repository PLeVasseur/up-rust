// SPDX-License-Identifier: Apache-2.0
//! Example test transport supporting classic and owned sends, with injectable link faults.
//! Classic sends drive callbacks inline. Zero bespoke scheduler or external dependencies.

use std::collections::{BTreeMap, VecDeque};
use std::future::poll_fn;
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

use up_rust::transport::spi::{self, ListenerHandle, ReservationPort, ReservationTicket};
use up_rust::{
    BoxFuture, CommitError, CommitReceipt, Exposure, ListenerGuard, ListenerId, LocalAuthority,
    MessageFilter, OwnedFrame, OwnedReservation, OwnedRouteConfig, OwnedSendError, RouteHandle,
    SendFuture, TransportId, TransportIdentity, TransportOrigin, UCode, UListener, UMessage,
    UOwnedTransport, UStatus, UTransport, UUri,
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

struct ListenerEntry {
    id: ListenerId,
    filter: MessageFilter,
    listener: Arc<dyn UListener>,
    refs: usize,
}

struct ClassicState {
    depth: usize,
    listeners: Vec<ListenerEntry>,
    pull_queue: VecDeque<UMessage>,
}

struct ClassicHub {
    authority: LocalAuthority,
    state: Mutex<ClassicState>,
}

impl ListenerHandle for ClassicHub {
    fn revoke(&self, id: ListenerId) -> Result<(), UStatus> {
        let mut state = self.state.lock().map_err(|_| UCode::Internal)?;
        let Some(pos) = state.listeners.iter().position(|entry| entry.id == id) else {
            return Err(UCode::NotFound.into());
        };
        if let Some(entry) = state.listeners.get_mut(pos) {
            entry.refs = entry.refs.saturating_sub(1);
            if entry.refs == 0 {
                state.listeners.swap_remove(pos);
            }
        }
        Ok(())
    }
}

struct State {
    link: Link,
    route: Option<OwnedRouteConfig>,
    open: BTreeMap<u64, u64>,
    reserved_bytes: u64,
    frames: VecDeque<OwnedFrame>,
    wakers: Vec<Waker>,
}

impl Default for State {
    fn default() -> Self {
        State {
            link: Link::Up,
            route: None,
            open: BTreeMap::new(),
            reserved_bytes: 0,
            frames: VecDeque::new(),
            wakers: Vec::new(),
        }
    }
}

pub(crate) struct NetworkTransport {
    id: TransportId,
    classic: Arc<ClassicHub>,
    state: Mutex<State>,
}

const ROUTE: RouteHandle = RouteHandle::new(TransportOrigin(77), 0, 0);

impl NetworkTransport {
    pub(crate) fn new(id: TransportId, authority: LocalAuthority) -> Result<Self, UStatus> {
        Self::with_depth(id, authority, 64)
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "fallible signature matches transport constructors in integration tests"
    )]
    pub(crate) fn with_depth(
        id: TransportId,
        authority: LocalAuthority,
        depth: usize,
    ) -> Result<Self, UStatus> {
        Ok(NetworkTransport {
            id,
            classic: Arc::new(ClassicHub {
                authority,
                state: Mutex::new(ClassicState {
                    depth,
                    listeners: Vec::new(),
                    pull_queue: VecDeque::new(),
                }),
            }),
            state: Mutex::default(),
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

    fn wake(&self) {
        let wakers = std::mem::take(&mut lock(&self.state).wakers);
        for waker in wakers {
            waker.wake();
        }
    }
}

impl TransportIdentity for NetworkTransport {
    fn transport_id(&self) -> TransportId {
        self.id
    }
}

impl NetworkTransport {
    fn publish<'a>(
        sender: impl std::ops::Deref<Target = Self> + Send + 'a,
        message: UMessage,
    ) -> SendFuture<'a> {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = flag.clone();
        SendFuture::new(
            Box::pin(async move {
                let matched: Vec<Arc<dyn UListener>> = {
                    let mut classic = lock(&sender.classic.state);
                    let list: Vec<Arc<dyn UListener>> = classic
                        .listeners
                        .iter()
                        .filter(|entry| {
                            entry
                                .filter
                                .accepts(&sender.classic.authority, message.attributes())
                        })
                        .map(|entry| Arc::clone(&entry.listener))
                        .collect();
                    if list.is_empty() {
                        if classic.pull_queue.len() >= classic.depth {
                            return Err(CommitError::not_exposed(UCode::ResourceExhausted.into()));
                        }
                        observed.store(true, std::sync::atomic::Ordering::Release);
                        classic.pull_queue.push_back(message);
                        return Ok(());
                    }
                    observed.store(true, std::sync::atomic::Ordering::Release);
                    list
                };
                for listener in matched {
                    if let Err(msg) = listener.try_on_receive(message.clone()) {
                        listener.on_receive(msg).await;
                    }
                }
                Ok(())
            }),
            flag,
        )
    }
}

impl UTransport for NetworkTransport {
    fn send(&self, message: UMessage) -> SendFuture<'_> {
        Self::publish(self, message)
    }

    fn send_owned(self: Arc<Self>, message: UMessage) -> SendFuture<'static> {
        Self::publish(self, message)
    }

    fn receive<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
    ) -> BoxFuture<'a, Result<UMessage, UStatus>> {
        Box::pin(async move {
            let filter = MessageFilter::new(source, sink)?;
            let mut classic = lock(&self.classic.state);
            let pos = classic
                .pull_queue
                .iter()
                .position(|msg| filter.accepts(&self.classic.authority, msg.attributes()));
            match pos.and_then(|idx| classic.pull_queue.remove(idx)) {
                Some(msg) => Ok(msg),
                None => Err(UStatus::fail(UCode::NotFound, "no matching message queued")),
            }
        })
    }

    fn register_listener<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
        listener: Arc<dyn UListener>,
    ) -> BoxFuture<'a, Result<ListenerGuard, UStatus>> {
        Box::pin(async move {
            let filter = MessageFilter::new(source, sink)?;
            let mut classic = lock(&self.classic.state);
            if let Some(existing) = classic.listeners.iter_mut().find(|entry| {
                entry.filter.resolved_eq(&filter, &self.classic.authority)
                    && Arc::ptr_eq(&entry.listener, &listener)
            }) {
                existing.refs = existing.refs.saturating_add(1);
                let id = existing.id;
                return Ok(spi::listener_guard(
                    id,
                    Arc::clone(&self.classic) as Arc<dyn ListenerHandle>,
                ));
            }
            let id = ListenerId::try_issue()?;
            classic.listeners.push(ListenerEntry {
                id,
                filter,
                listener,
                refs: 1,
            });
            Ok(spi::listener_guard(
                id,
                Arc::clone(&self.classic) as Arc<dyn ListenerHandle>,
            ))
        })
    }
}

impl ReservationPort for NetworkTransport {
    fn commit_reserved(
        &self,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'_>, OwnedSendError> {
        self.commit_reserved_now(ticket, frame)
    }

    fn commit_reserved_owned(
        self: Arc<Self>,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'static>, OwnedSendError> {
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
            poll_fn(|context| {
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
                    state.wakers.push(context.waker().clone());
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
            poll_fn(|context| {
                let mut state = lock(&self.state);
                match state.frames.pop_front() {
                    Some(frame) => Poll::Ready(Ok(frame)),
                    None => {
                        state.wakers.push(context.waker().clone());
                        Poll::Pending
                    }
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
    ) -> Result<CommitReceipt<'static>, OwnedSendError> {
        let refused = |code: UCode, message: &str| UStatus::fail(code, message);
        let mut state = lock(&self.state);
        let Some(bytes) = state.open.remove(&ticket.key()) else {
            drop(state);
            let status = refused(UCode::FailedPrecondition, "unknown ticket");
            return Err(OwnedSendError::not_exposed(status, frame));
        };
        state.reserved_bytes = state.reserved_bytes.saturating_sub(bytes);
        let matches_route = state.route.as_ref().is_some_and(|cfg| {
            cfg.addresses()
                .accepts(&self.classic.authority, frame.attributes())
        });
        if !matches_route {
            drop(state);
            self.wake();
            return Err(OwnedSendError::not_exposed(
                refused(UCode::InvalidArgument, "frame does not match route filter"),
                frame,
            ));
        }
        let result = match state.link {
            Link::Up => {
                state.frames.push_back(frame);
                Ok(CommitReceipt::Ready)
            }
            Link::DelayedAck => {
                state.frames.push_back(frame);
                Ok(CommitReceipt::Pending(SendFuture::new(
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
