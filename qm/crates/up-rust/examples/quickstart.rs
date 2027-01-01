// SPDX-License-Identifier: Apache-2.0
//! `up-rust` quickstart: a status, a message with the application's own codec, `up-core` v2
//! `Tx`/`Rx` interop, and the three async SDK transport capabilities.
//!
//! Run it from the repository root:
//!
//! ```text
//! cargo run --manifest-path qm/Cargo.toml --example quickstart
//! ```

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::sync::{Arc, Mutex};

// Compile the example executor here without enabling a runtime in the SDK.
#[path = "../src/rt.rs"]
pub mod rt;
use rt::block_on;
use up_rust::transport::spi::{
    self, FillRefused, ListenerHandle, LoanPort, LoanToken, ReservationPort, ReservationTicket,
    TokenRefused,
};
use up_rust::up_core::profiles::compact::Loopback;
use up_rust::{
    AdmissionPath, BoxFuture, CommitError, CommitReceipt, EncodingId, ListenerGuard, ListenerId,
    LoanRequest, LocalAuthority, MessageFilter, OwnedBudget, OwnedFrame, OwnedReservation,
    OwnedRouteConfig, OwnedSendError, ReadLoan, RouteDirection, RouteHandle, RouteSetup, RouteSpec,
    Rx, SendFuture, TransportHandle, TransportId, TransportIdentity, TransportOrigin, Tx,
    UAttributes, UCode, UListener, UMessage, UOwnedTransport, UStatus, UTransport, UUri,
    UZeroCopyByteTransport, UuidGenerator, WireDecoder, WireEncoder, WireFormatId, WriteLoan,
    ZeroCopyDomain, forward_loan,
};

/// The application's codec. A real one comes from a wire crate; `up-rust` has none.
struct Text;

const TEXT: EncodingId = EncodingId(0xF000);

impl WireEncoder<str> for Text {
    fn encode(&self, value: &str, out: &mut Vec<u8>) -> Result<(), UStatus> {
        out.extend_from_slice(value.as_bytes());
        Ok(())
    }
}

impl WireDecoder<String> for Text {
    fn decode(&self, bytes: &[u8]) -> Result<String, UStatus> {
        String::from_utf8(bytes.to_vec())
            .map_err(|_| UStatus::fail(UCode::InvalidArgument, "the payload is not UTF-8"))
    }
}

struct Printer;

impl UListener for Printer {
    fn on_receive(&self, message: UMessage) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match message.decode(&Text) {
                Ok(text) => println!("listener: {text:?} from {}", message.attributes().source()),
                Err(status) => println!("listener: {status}"),
            }
        })
    }
}

/// Minimal example transport implementing Classic, Owned, and Zero-Copy traits without any
/// cooperative scheduler. Real applications choose a transport crate such as `up-transport-inmemory`.
struct DemoTransport {
    id: TransportId,
    domain: ZeroCopyDomain,
    authority: LocalAuthority,
    classic: Arc<DemoClassic>,
    owned: Mutex<DemoOwned>,
    loans: Mutex<DemoLoans>,
}

struct DemoListenerEntry {
    id: ListenerId,
    filter: MessageFilter,
    listener: Arc<dyn UListener>,
}

#[derive(Default)]
struct DemoClassic {
    listeners: Mutex<Vec<DemoListenerEntry>>,
}

impl ListenerHandle for DemoClassic {
    fn revoke(&self, id: ListenerId) -> Result<(), UStatus> {
        let mut list = self.listeners.lock().map_err(|_| UCode::Internal)?;
        let Some(pos) = list.iter().position(|entry| entry.id == id) else {
            return Err(UCode::NotFound.into());
        };
        let _ = list.swap_remove(pos);
        Ok(())
    }
}

#[derive(Default)]
struct DemoOwned {
    tickets: BTreeMap<u64, RouteHandle>,
    queues: BTreeMap<RouteHandle, VecDeque<OwnedFrame>>,
    next_route: u32,
}

struct DemoSlot {
    key: u64,
    route: RouteHandle,
    attributes: UAttributes,
    bytes: Vec<u8>,
    written: Option<usize>,
}

#[derive(Default)]
struct DemoLoans {
    routes: BTreeMap<RouteHandle, RouteSetup>,
    writing: BTreeMap<u64, DemoSlot>,
    queued: BTreeMap<RouteHandle, VecDeque<DemoSlot>>,
    reading: BTreeMap<u64, DemoSlot>,
    next_route: u32,
}

impl DemoTransport {
    fn try_new(id: TransportId) -> Result<Self, UStatus> {
        Ok(Self {
            id,
            domain: ZeroCopyDomain::try_issue()?,
            authority: LocalAuthority::unnamed(),
            classic: Arc::default(),
            owned: Mutex::default(),
            loans: Mutex::default(),
        })
    }

    fn origin(&self) -> TransportOrigin {
        TransportOrigin(u32::try_from(self.id.0).unwrap_or(1))
    }

    fn prepare_owned_route(&self, _cfg: OwnedRouteConfig) -> Result<RouteHandle, UStatus> {
        let mut owned = self.owned.lock().map_err(|_| UCode::Internal)?;
        let idx = owned.next_route;
        owned.next_route = idx.checked_add(1).ok_or(UCode::ResourceExhausted)?;
        let handle = RouteHandle::new(self.origin(), idx, 0);
        owned.queues.insert(handle, VecDeque::new());
        Ok(handle)
    }

    fn prepare_loan_route(&self, setup: RouteSetup) -> Result<RouteHandle, UStatus> {
        let mut loans = self.loans.lock().map_err(|_| UCode::Internal)?;
        let idx = loans.next_route;
        loans.next_route = idx.checked_add(1).ok_or(UCode::ResourceExhausted)?;
        let handle = RouteHandle::new(self.origin(), idx, 0);
        loans.routes.insert(handle, setup);
        loans.queued.insert(handle, VecDeque::new());
        Ok(handle)
    }

    fn deliver_classic(&self, message: UMessage) -> BoxFuture<'_, Result<(), CommitError>> {
        Box::pin(async move {
            let matched: Vec<Arc<dyn UListener>> = {
                let list = self
                    .classic
                    .listeners
                    .lock()
                    .map_err(|_| CommitError::not_exposed(UCode::Internal.into()))?;
                list.iter()
                    .filter(|entry| entry.filter.accepts(&self.authority, message.attributes()))
                    .map(|entry| Arc::clone(&entry.listener))
                    .collect()
            };
            for listener in matched {
                if let Err(msg) = listener.try_on_receive(message.clone()) {
                    listener.on_receive(msg).await;
                }
            }
            Ok(())
        })
    }
}

impl TransportIdentity for DemoTransport {
    fn transport_id(&self) -> TransportId {
        self.id
    }
}

impl UTransport for DemoTransport {
    fn send(&self, message: UMessage) -> SendFuture<'_> {
        SendFuture::not_exposed(self.deliver_classic(message))
    }

    fn send_owned(self: Arc<Self>, message: UMessage) -> SendFuture<'static> {
        SendFuture::not_exposed(Box::pin(async move { self.deliver_classic(message).await }))
    }

    fn register_listener<'a>(
        &'a self,
        source: &'a UUri,
        sink: Option<&'a UUri>,
        listener: Arc<dyn UListener>,
    ) -> BoxFuture<'a, Result<ListenerGuard, UStatus>> {
        Box::pin(async move {
            let filter = MessageFilter::new(source, sink)?;
            let lid = ListenerId::try_issue()?;
            let mut list = self.classic.listeners.lock().map_err(|_| UCode::Internal)?;
            list.push(DemoListenerEntry {
                id: lid,
                filter,
                listener,
            });
            Ok(spi::listener_guard(
                lid,
                Arc::clone(&self.classic) as Arc<dyn ListenerHandle>,
            ))
        })
    }
}

impl ReservationPort for DemoTransport {
    fn commit_reserved(
        &self,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'_>, OwnedSendError> {
        let mut owned = match self.owned.lock() {
            Ok(guard) => guard,
            Err(_) => return Err(OwnedSendError::not_exposed(UCode::Internal.into(), frame)),
        };
        let Some(route) = owned.tickets.remove(&ticket.key()) else {
            return Err(OwnedSendError::not_exposed(
                UCode::FailedPrecondition.into(),
                frame,
            ));
        };
        if let Some(queue) = owned.queues.get_mut(&route) {
            queue.push_back(frame);
            Ok(CommitReceipt::Ready)
        } else {
            Err(OwnedSendError::not_exposed(UCode::NotFound.into(), frame))
        }
    }

    fn commit_reserved_owned(
        self: Arc<Self>,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'static>, OwnedSendError> {
        self.commit_reserved(ticket, frame)
            .map(|_| CommitReceipt::Ready)
    }

    fn abort_reserved(&self, ticket: ReservationTicket) {
        if let Ok(mut owned) = self.owned.lock() {
            let _ = owned.tickets.remove(&ticket.key());
        }
    }
}

impl UOwnedTransport for DemoTransport {
    fn reserve_owned(
        &self,
        route: RouteHandle,
        payload_len: Option<usize>,
    ) -> BoxFuture<'_, Result<OwnedReservation<'_>, UStatus>> {
        Box::pin(async move {
            let mut owned = self.owned.lock().map_err(|_| UCode::Internal)?;
            if !owned.queues.contains_key(&route) {
                return Err(UCode::NotFound.into());
            }
            let ticket = ReservationTicket::try_issue(payload_len)?;
            owned.tickets.insert(ticket.key(), route);
            Ok(spi::owned_reservation(self, ticket))
        })
    }

    fn receive_owned(&self, route: RouteHandle) -> BoxFuture<'_, Result<OwnedFrame, UStatus>> {
        Box::pin(async move {
            let mut owned = self.owned.lock().map_err(|_| UCode::Internal)?;
            owned
                .queues
                .get_mut(&route)
                .ok_or(UCode::NotFound)?
                .pop_front()
                .ok_or_else(|| UCode::Unavailable.into())
        })
    }
}

impl LoanPort for DemoTransport {
    fn fill_slot(
        &self,
        token: &LoanToken,
        fill: &mut dyn FnMut(&mut [u8]),
    ) -> Result<(), FillRefused> {
        let mut bytes = {
            let mut loans = self
                .loans
                .lock()
                .map_err(|_| FillRefused::Status(UCode::Internal.into()))?;
            let slot = loans
                .writing
                .get_mut(&token.key())
                .ok_or_else(|| FillRefused::Status(UCode::FailedPrecondition.into()))?;
            std::mem::take(&mut slot.bytes)
        };
        fill(&mut bytes);
        if let Ok(mut loans) = self.loans.lock()
            && let Some(slot) = loans.writing.get_mut(&token.key())
        {
            slot.bytes = bytes;
        }
        Ok(())
    }

    fn commit_slot(
        &self,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'_>, CommitError> {
        let mut loans = self
            .loans
            .lock()
            .map_err(|_| CommitError::not_exposed(UCode::Internal.into()))?;
        let mut slot = loans
            .writing
            .remove(&token.key())
            .ok_or_else(|| CommitError::not_exposed(UCode::FailedPrecondition.into()))?;
        slot.written = written;
        let queue = loans
            .queued
            .get_mut(&slot.route)
            .ok_or_else(|| CommitError::not_exposed(UCode::NotFound.into()))?;
        queue.push_back(slot);
        Ok(CommitReceipt::Ready)
    }

    fn commit_slot_owned(
        self: Arc<Self>,
        token: LoanToken,
        written: Option<usize>,
    ) -> Result<CommitReceipt<'static>, CommitError> {
        self.commit_slot(token, written)
            .map(|_| CommitReceipt::Ready)
    }

    fn abort_slot(&self, token: LoanToken) {
        if let Ok(mut loans) = self.loans.lock() {
            let _ = loans.writing.remove(&token.key());
        }
    }

    fn read_slot(
        &self,
        token: &LoanToken,
        visit: &mut dyn FnMut(Option<&[u8]>),
    ) -> Result<(), UStatus> {
        let (bytes, written) = {
            let loans = self.loans.lock().map_err(|_| UCode::Internal)?;
            let slot = loans
                .reading
                .get(&token.key())
                .ok_or(UCode::FailedPrecondition)?;
            (slot.bytes.clone(), slot.written)
        };
        visit(written.and_then(|len| bytes.get(..len)));
        Ok(())
    }

    fn return_slot(&self, token: LoanToken) -> Result<(), TokenRefused> {
        let Ok(mut loans) = self.loans.lock() else {
            return Err(TokenRefused {
                status: UCode::Internal.into(),
                token: Some(token),
            });
        };
        if loans.reading.remove(&token.key()).is_some() {
            Ok(())
        } else {
            Err(TokenRefused {
                status: UCode::FailedPrecondition.into(),
                token: Some(token),
            })
        }
    }

    fn defer_return_slot(&self, token: LoanToken) {
        let _ = self.return_slot(token);
    }
}

impl UZeroCopyByteTransport for DemoTransport {
    fn domain(&self) -> ZeroCopyDomain {
        self.domain
    }

    fn try_reserve_loan<'a>(&'a self, request: LoanRequest<'_>) -> Result<WriteLoan<'a>, UStatus> {
        let mut loans = self.loans.lock().map_err(|_| UCode::Internal)?;
        let setup = loans
            .routes
            .get(&request.route())
            .copied()
            .ok_or(UCode::NotFound)?;
        let max = usize::try_from(setup.max_payload_len()).unwrap_or(usize::MAX);
        if request.payload_len().is_some_and(|len| len > max) {
            return Err(UCode::InvalidArgument.into());
        }
        let token = LoanToken::try_issue(0, 0)?;
        let len = request.payload_len().unwrap_or(0);
        loans.writing.insert(
            token.key(),
            DemoSlot {
                key: token.key(),
                route: request.route(),
                attributes: request.attributes().clone(),
                bytes: vec![0; len],
                written: request.payload_len(),
            },
        );
        Ok(spi::write_loan(self, token, &request))
    }

    fn reserve_loan<'a: 'r, 'r>(
        &'a self,
        request: LoanRequest<'r>,
    ) -> BoxFuture<'r, Result<WriteLoan<'a>, UStatus>> {
        Box::pin(async move { self.try_reserve_loan(request) })
    }

    fn receive_loan(&self, route: RouteHandle) -> BoxFuture<'_, Result<ReadLoan<'_>, UStatus>> {
        Box::pin(async move {
            let (token, attrs, len) = {
                let mut loans = self.loans.lock().map_err(|_| UCode::Internal)?;
                let mut slot = loans
                    .queued
                    .get_mut(&route)
                    .ok_or(UCode::NotFound)?
                    .pop_front()
                    .ok_or(UCode::Unavailable)?;
                let token = LoanToken::try_issue(0, 0)?;
                slot.key = token.key();
                let attrs = slot.attributes.clone();
                let len = slot.written;
                loans.reading.insert(slot.key, slot);
                (token, attrs, len)
            };
            spi::read_loan(self, token, attrs, len)
        })
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    // Statuses.
    let missing = UStatus::fail(UCode::NotFound, "no such entity");
    println!("status: {} or {missing}", UStatus::ok());

    // A header names the topic and says how the payload is encoded.
    struct ExampleDraw;
    impl up_rust::platform::EntropySource for ExampleDraw {
        fn fill_u64(&self) -> Result<u64, up_rust::UStatus> {
            Ok(42)
        }
    }
    // Example only. Supply a vetted entropy source in production.
    let ids = UuidGenerator::with_providers(
        Arc::new(up_rust::platform::SystemWallClock),
        Arc::new(ExampleDraw),
    );
    let topic: UUri = "//vehicle-1/10AB/1/1/8001".parse()?;
    let header = || -> Result<UAttributes, Box<dyn Error>> {
        Ok(UAttributes::publish(ids.generate()?, topic.clone())?.with_encoding(TEXT))
    };

    // Synchronous `up-core` v2 `Tx`/`Rx` round-trip via first-class `up_core::UMessage`.
    let mut core_bus = Loopback::<2, 64>::new(TransportOrigin(1));
    let core_setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        64,
    )?;
    let core_route =
        core_bus.prepare_tx(RouteSpec::new(&topic, None, WireFormatId(1)), core_setup)?;
    let core_msg = UMessage::encode(header()?, "up-core-v2", &Text)?;
    core_bus.send(
        core_route,
        &core_msg.try_as_core_message()?,
        WireFormatId(1),
    )?;
    let mark = core_bus.drain_mark();
    let seen = core_bus
        .recv(core_route, mark, |rx| Ok(UMessage::try_from(rx)))?
        .ok_or("missing core frame")??;
    println!("core Tx/Rx: {:?}", seen.decode(&Text)?);

    // Async SDK capabilities on a transport handle.
    let bus = Arc::new(DemoTransport::try_new(TransportId(1))?);
    let handle = TransportHandle::new(TransportId(1))
        .with_classic(bus.clone())?
        .with_owned(bus.clone())?
        .with_zero_copy(bus.clone())?;
    println!("handle: {:?}", handle.capabilities());

    // Classic: send a message, and a listener gets it.
    let listener = block_on(bus.register_listener(&topic, None, Arc::new(Printer)))?;
    block_on(handle.send_owned(UMessage::encode(header()?, "classic", &Text)?))?;
    block_on(listener.unregister())?;

    // Owned: reserve room on a prepared route, then hand the frame over.
    let budget = OwnedBudget::new()
        .with_sender_limit(1)
        .with_receiver_limit(4)
        .with_return_limit(4)
        .with_work_limit(8)
        .with_max_payload_bytes(256);
    let both = RouteDirection::Bidirectional;
    let route = bus.prepare_owned_route(OwnedRouteConfig::new(both, &topic, None, budget)?)?;
    let frame = OwnedFrame::from(UMessage::encode(header()?, "owned", &Text)?);
    block_on(
        block_on(bus.reserve_owned(route, frame.try_payload_len()?))?
            .commit(frame)
            .map_err(|e| e.abandon())?,
    )?;
    let received = block_on(bus.receive_owned(route))?.try_into_message()?;
    println!("owned: {:?}", received.decode(&Text)?);

    // Zero-copy: write into the loaned slot, publish it, read it in place.
    let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, both, 64, 256)?;
    let route = bus.prepare_loan_route(setup)?;
    let (hdr, text) = (header()?, b"zero-copy");
    let request = LoanRequest::new(route, &hdr, Some(text.len()))?;
    let filled = block_on(bus.reserve_loan(request))?
        .write_all(text)
        .map_err(|refused| refused.abandon())?;
    block_on(filled.commit()?)?;

    // Another transport gets the frame with one copy, because it has memory of its own.
    let other = DemoTransport::try_new(TransportId(2))?;
    let there = other.prepare_loan_route(setup)?;
    let loan = block_on(bus.receive_loan(route))?;
    let path = block_on(forward_loan(loan, &other, there)).map_err(|refused| refused.abandon())?;
    let loan = block_on(other.receive_loan(there))?;
    let text = loan.with_payload(|payload| payload.map(|bytes| Text.decode(bytes)))?;
    println!(
        "zero-copy: {:?} after {} copy",
        text.transpose()?,
        path.copies()
    );
    loan.return_loan().map_err(|refused| refused.abandon())?;

    println!("quickstart OK");
    Ok(())
}
