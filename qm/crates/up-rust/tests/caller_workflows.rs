// SPDX-License-Identifier: Apache-2.0
//! Application and transport workflows exercised through the public SDK.
//! Covers delivery, capacity limits, payload presence, forwarding, and typed routes.

// The callers index what they have just built; a wrong index should stop the test.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod downstream;
mod support;

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use downstream::network::{Link, NetworkTransport};
use downstream::waiting_loan::{TestPool, WaitingLoanTransport};
use downstream::{
    RAW, Recorder, TestResult, block_on, code, header, id, message, poll_once, topic,
};
use up_core::UStatusCode;
use up_core::wire::{NoEnvelope, WireCodec, encode_framed};
use up_rust::{
    AdmissionPath, AuthorityName, Capability, EncodingId, Exposure, FillCause, ForwardPath,
    LayoutIdentity, LoanRequest, LocalAuthority, LocalAuthorityError, OwnedBudget, OwnedFrame,
    OwnedPayload, OwnedRouteConfig, PayloadSizing, RouteBinding, RouteDirection, RouteHandle,
    RouteSetup, TransportHandle, TransportId, TransportIdentity, TransportOrigin, TypedRoute,
    UAttributes, UCode, UMessage, UOwnedTransport, UStatus, UTransport, UTypedZeroCopyTransport,
    UUri, UZeroCopyByteTransport, UpNativeLayout, WireDecoder, WireEncoder, WireFormatId,
    forward_loan,
};

fn loan_setup(max_payload_len: u32) -> Result<RouteSetup, UStatus> {
    let path = AdmissionPath::DirectTrustedSealed;
    let both = RouteDirection::Bidirectional;
    Ok(RouteSetup::new(path, both, 64, max_payload_len)?)
}

fn owned_route(sender_limit: u32, max_payload: u32) -> Result<OwnedRouteConfig, Box<dyn Error>> {
    let budget = OwnedBudget::new()
        .with_sender_limit(sender_limit)
        .with_receiver_limit(4)
        .with_return_limit(4)
        .with_work_limit(8)
        .with_max_payload_bytes(max_payload);
    let both = RouteDirection::Bidirectional;
    Ok(OwnedRouteConfig::new(both, &topic()?, None, budget)?)
}

/// UTF-8 text, which counts how often it decodes.
#[derive(Default)]
struct Text {
    decoded: AtomicUsize,
}

impl WireEncoder<str> for Text {
    fn encode(&self, value: &str, out: &mut Vec<u8>) -> Result<(), UStatus> {
        out.extend_from_slice(value.as_bytes());
        Ok(())
    }
}

impl WireDecoder<String> for Text {
    fn decode(&self, bytes: &[u8]) -> Result<String, UStatus> {
        self.decoded.fetch_add(1, Ordering::Relaxed);
        String::from_utf8(bytes.to_vec())
            .map_err(|_| UStatus::fail(UCode::InvalidArgument, "not UTF-8"))
    }
}

// Publish and listen

#[test]
fn an_application_publishes_and_listens() -> TestResult {
    let bus = Arc::new(NetworkTransport::new(
        TransportId(1),
        LocalAuthority::unnamed(),
    )?);
    let handle = TransportHandle::new(TransportId(1)).with_classic(bus.clone())?;
    let (ids, text, topic) = (support::generator(), Text::default(), topic()?);

    let recorder = Arc::new(Recorder::pausing(2));
    let registration = block_on(bus.register_listener(&topic, None, recorder.clone()))?;

    let header = UAttributes::publish(ids.generate()?, topic.clone())?.with_encoding(RAW);
    let message = UMessage::encode(header, "speed=65", &text)?;
    assert_eq!(block_on(handle.send(message.clone()))?, Capability::Classic);
    let seen = recorder.finished();
    assert_eq!(seen, [message]);
    let first = seen.first().ok_or("one message")?;
    assert_eq!(first.decode(&text)?, "speed=65");
    assert_eq!(first.attributes().source(), &topic);

    // An application can also hold its codec as a trait object.
    let codec: &dyn WireDecoder<String> = &text;
    assert_eq!(first.decode(codec)?, "speed=65");

    block_on(registration.unregister())?;
    let again = block_on(registration.unregister());
    assert_eq!(code(again), Some(UCode::NotFound));
    Ok(())
}

// Write and commit

/// A failure of the application's own encoder.
#[derive(Debug, PartialEq)]
struct SensorFault;

impl std::fmt::Display for SensorFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the sensor stopped part way")
    }
}

impl Error for SensorFault {}

#[test]
fn a_failed_write_is_never_published_and_can_be_retried() -> TestResult {
    let bus = WaitingLoanTransport::non_blocking(TransportId(1), TestPool::try_new(1, 8)?);
    let route = bus.prepare_route(loan_setup(8)?)?;
    let header = header(1, true)?;

    let loan = block_on(bus.reserve_loan(LoanRequest::new(route, &header, Some(8))?))?;
    let refused = loan.fill(|slot| {
        slot.fill(0xEE);
        Err(SensorFault)
    });
    let refused = refused.err().ok_or("the writer failed")?;
    assert_eq!(refused.cause(), &FillCause::Writer(SensorFault));
    assert_eq!(
        code(block_on(bus.receive_loan(route))),
        Some(UCode::Unavailable)
    );

    // The only slot is still ours, and none of the failed bytes is left in it.
    assert_eq!(bus.pool().free_slots(), 0);
    let filled = refused
        .into_loan()
        .fill(|slot| {
            assert_eq!(slot, [0; 8]);
            slot[..4].copy_from_slice(b"good");
            Ok::<_, Infallible>(4)
        })
        .map_err(|refused| refused.abandon())?;
    block_on(filled.commit()?)?;
    let loan = block_on(bus.receive_loan(route))?;
    assert_eq!(
        loan.with_payload(|p| p.map(<[u8]>::to_vec))?,
        Some(b"good".to_vec())
    );
    drop(loan);
    assert_eq!(bus.pool().free_slots(), 1);
    Ok(())
}

#[test]
fn a_refused_owned_commit_returns_the_exact_frame() -> TestResult {
    let net = NetworkTransport::new(TransportId(2), "vehicle-1".parse()?)?;
    let route = net.prepare_owned_route(owned_route(2, 64)?);
    let rope = OwnedPayload::from_chunks(vec![b"head".to_vec(), b"tail".to_vec()]);
    let frame = OwnedFrame::from_parts(header(1, true)?, Some(rope))?;

    let small = block_on(net.reserve_owned(route, Some(4)))?;
    let refused = small.commit(frame).err().ok_or("8 bytes do not fit 4")?;
    assert_eq!(
        refused.status().canonical_code(),
        Some(UCode::InvalidArgument)
    );
    assert_eq!(net.open_reservations(), 0);

    // The frame came back without a copy: it still has its two chunks.
    let frame = refused.into_parts().1;
    assert_eq!(frame.payload().map(OwnedPayload::chunk_count), Some(2));

    // The link is down: sending again is safe.
    net.set_link(Link::Down);
    let room = block_on(net.reserve_owned(route, frame.payload_len()))?;
    let refused = room.commit(frame).err().ok_or("the link is down")?;
    assert_eq!(refused.exposure(), Exposure::NotExposed);

    // The acknowledgement was lost: sending again could deliver the frame twice.
    net.set_link(Link::AckLost);
    let room = block_on(net.reserve_owned(route, refused.frame().payload_len()))?;
    let refused = room
        .commit(refused.into_parts().1)
        .err()
        .ok_or("no acknowledgement")?;
    assert_eq!(refused.exposure(), Exposure::Uncertain);

    net.set_link(Link::Up);
    let fresh = OwnedFrame::from(message(2, Some(b"headtail"))?);
    let room = block_on(net.reserve_owned(route, fresh.payload_len()))?;
    block_on(room.commit(fresh).map_err(|e| e.abandon())?)?;
    let received = block_on(net.receive_owned(route))?.try_into_message()?;
    assert_eq!(received.try_payload()?, Some(&b"headtail"[..]));
    Ok(())
}

/// A native type with three bytes of padding, written field by field via `up_core::WireCodec`.
struct Speed;

impl WireCodec for Speed {
    type Message = (u8, u32);

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(0x5EED)
    }

    fn encode(&self, value: &(u8, u32), out: &mut [u8]) -> Result<usize, UStatusCode> {
        let out = out.get_mut(..8).ok_or(UCode::InvalidArgument)?;
        out[0] = value.0;
        out[4..].copy_from_slice(&value.1.to_le_bytes());
        Ok(8)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut (u8, u32)) -> Result<(), UStatusCode> {
        let bytes: &[u8; 8] = bytes.try_into().map_err(|_| UCode::InvalidArgument)?;
        let [unit, _, _, _, value @ ..] = *bytes;
        *out = (unit, u32::from_le_bytes(value));
        Ok(())
    }
}

#[test]
fn native_values_go_straight_into_the_slot() -> TestResult {
    let bus = WaitingLoanTransport::non_blocking(TransportId(1), TestPool::try_new(1, 8)?);
    let route = bus.prepare_route(loan_setup(8)?)?;
    let header = header(1, true)?;
    publish(&bus, route, &header, &[0xFF; 8])?;
    drop(block_on(bus.receive_loan(route))?);

    // The codec's refusal is an ordinary writer error.
    let short = block_on(bus.reserve_loan(LoanRequest::new(route, &header, Some(7))?))?;
    let refused = short.fill(|slot| encode_framed(&Speed, &NoEnvelope, &(1, 65), slot));
    let cause = refused.err().ok_or("7 bytes are too few")?.abandon();
    assert_eq!(cause, FillCause::Writer(UCode::InvalidArgument.into()));

    let loan = block_on(bus.reserve_loan(LoanRequest::new(route, &header, Some(8))?))?;
    let filled = loan.fill(|slot| encode_framed(&Speed, &NoEnvelope, &(1, 65), slot));
    block_on(filled.map_err(|refused| refused.abandon())?.commit()?)?;
    let loan = block_on(bus.receive_loan(route))?;
    let seen = loan.with_payload(|payload| {
        payload.map(|bytes| {
            let mut decoded = (0u8, 0u32);
            Speed.decode_into(bytes, &mut decoded).map(|()| decoded)
        })
    })?;
    assert_eq!(seen, Some(Ok((1, 65))));
    // The padding shows nothing of the frame that was in the slot before.
    let padding = loan.with_payload(|payload| payload.map(|bytes| bytes[1..4].to_vec()))?;
    assert_eq!(padding, Some(vec![0; 3]));
    Ok(())
}

// Resource limits

#[test]
fn the_integrator_picks_every_capacity() -> TestResult {
    // A queue of zero refuses everything and loses nothing silently.
    let net_none = NetworkTransport::with_depth(TransportId(1), LocalAuthority::unnamed(), 0)?;
    let refused = block_on(net_none.send(message(1, None)?)).map_err(|e| e.into_parts().0);
    assert_eq!(code(refused), Some(UCode::ResourceExhausted));

    // A pool without slots, and a pool whose slots hold no payload byte.
    let none = WaitingLoanTransport::non_blocking(TransportId(1), TestPool::try_new(0, 0)?);
    let absent = header(1, false)?;
    let route = none.prepare_route(loan_setup(0)?)?;
    let refused = block_on(none.reserve_loan(LoanRequest::new(route, &absent, None)?));
    assert_eq!(code(refused), Some(UCode::ResourceExhausted));
    assert_eq!(
        code(none.prepare_route(loan_setup(1)?)),
        Some(UCode::InvalidArgument)
    );

    let bus = WaitingLoanTransport::non_blocking(TransportId(2), TestPool::try_new(2, 32)?);
    let present = header(2, true)?;
    let setup = loan_setup(16)?.with_sizing(PayloadSizing::Fixed);
    let route = bus.prepare_route(setup)?;

    // A payload beyond the route is a mistake, a full pool is not.
    let request = |len| LoanRequest::new(route, &present, Some(len));
    let too_long = block_on(bus.reserve_loan(request(17)?));
    assert_eq!(code(too_long), Some(UCode::InvalidArgument));
    let _held = [
        block_on(bus.reserve_loan(request(16)?))?,
        block_on(bus.reserve_loan(request(0)?))?,
    ];
    let full = block_on(bus.reserve_loan(request(1)?));
    assert_eq!(code(full), Some(UCode::ResourceExhausted));
    drop(_held);

    // On a fixed route a shorter payload is refused at commit, and the slot is free again.
    let short = block_on(bus.reserve_loan(request(16)?))?;
    let filled = short.write_all(b"short").map_err(|r| r.abandon())?;
    let refused = filled.commit().err().ok_or("the route is fixed")?;
    assert_eq!(
        refused.status().canonical_code(),
        Some(UCode::InvalidArgument)
    );
    assert_eq!(refused.exposure(), Exposure::NotExposed);
    assert_eq!(bus.pool().free_slots(), 2);

    // Owned routes enforce sender limit and payload bounds.
    let net = NetworkTransport::new(TransportId(2), LocalAuthority::unnamed())?;
    let route = net.prepare_owned_route(owned_route(1, 8)?);
    let held = block_on(net.reserve_owned(route, None))?;
    let mut full_fut = net.reserve_owned(route, None);
    assert!(poll_once(full_fut.as_mut()).is_pending());
    drop(full_fut);
    held.abort();
    block_on(net.reserve_owned(route, Some(8)))?.abort();
    let too_long = block_on(net.reserve_owned(route, Some(9)));
    assert_eq!(code(too_long), Some(UCode::InvalidArgument));
    Ok(())
}

// Payload presence

#[test]
fn absent_and_empty_payloads_stay_apart() -> TestResult {
    let net = NetworkTransport::new(TransportId(1), LocalAuthority::unnamed())?;
    let owned = net.prepare_owned_route(owned_route(2, 8)?);
    let bus = WaitingLoanTransport::non_blocking(TransportId(1), TestPool::try_new(2, 8)?);
    let loans = bus.prepare_route(loan_setup(8)?)?;
    let topic = topic()?;

    for payload in [None, Some(&b""[..]), Some(&b"\0"[..])] {
        let sent = message(1, payload)?;
        let len = payload.map(<[u8]>::len);

        // Classic. The decoder runs only when there is something to decode.
        block_on(net.send(sent.clone()))?;
        let received = block_on(net.receive(&topic, None))?;
        assert_eq!(received.try_payload()?, payload);
        let text = Text::default();
        let decoded = received.decode_optional(&text)?;
        assert_eq!(decoded.is_some(), payload.is_some());
        assert_eq!(received.decode(&text).is_ok(), payload.is_some());
        let runs = if payload.is_some() { 2 } else { 0 };
        assert_eq!(text.decoded.load(Ordering::Relaxed), runs);

        // Owned.
        let frame = OwnedFrame::from(sent.clone());
        assert_eq!(frame.payload_len(), len);
        block_on(
            block_on(net.reserve_owned(owned, len))?
                .commit(frame)
                .map_err(|e| e.abandon())?,
        )?;
        let frame = block_on(net.receive_owned(owned))?;
        assert_eq!(frame.payload_len(), len);
        assert_eq!(frame.try_into_message()?, sent);

        // Zero-copy.
        let request = LoanRequest::new(loans, sent.attributes(), len)?;
        let loan = block_on(bus.reserve_loan(request))?;
        let filled = match payload {
            Some(bytes) => loan.write_all(bytes),
            None => loan.without_payload(),
        };
        block_on(filled.map_err(|refused| refused.abandon())?.commit()?)?;
        let loan = block_on(bus.receive_loan(loans))?;
        assert_eq!(
            (loan.has_payload(), loan.payload_len()),
            (payload.is_some(), len)
        );
        assert!(loan.with_payload(|seen| seen == payload)?);
        assert_eq!(loan.attributes(), sent.attributes());
    }

    // A header that contradicts the payload never reaches a transport.
    let (absent, present) = (header(2, false)?, header(2, true)?);
    assert_eq!(
        UMessage::from_parts(absent.clone(), Some(Vec::new())),
        Err(up_rust::UAttributesValidationError::MissingEncoding)
    );
    assert_eq!(
        LoanRequest::new(loans, &absent, Some(0)),
        Err(up_rust::UAttributesValidationError::MissingEncoding)
    );
    assert_eq!(
        LoanRequest::new(loans, &present, None),
        Err(up_rust::UAttributesValidationError::UnexpectedEncoding)
    );
    let empty = OwnedPayload::from_vec(Vec::new());
    let refused = OwnedFrame::from_parts(absent.clone(), Some(empty));
    let refused = refused.err().ok_or("the header has no encoding")?;
    assert_eq!(
        (refused.attributes, refused.payload.is_some()),
        (absent, true)
    );

    // Neither do the two ways to complete a loan mix.
    let loan = block_on(bus.reserve_loan(LoanRequest::new(loans, &present, Some(0))?))?;
    let refused = loan
        .without_payload()
        .err()
        .ok_or("a payload is expected")?;
    assert_eq!(refused.cause(), &FillCause::PayloadExpected { reserved: 0 });

    // An owned reservation without a payload does not take an empty one.
    let room = block_on(net.reserve_owned(owned, None))?;
    let frame = OwnedFrame::from(message(3, Some(b""))?);
    let refused = room
        .commit(frame)
        .err()
        .ok_or("reservation has no payload")?;
    assert_eq!(refused.exposure(), Exposure::NotExposed);
    assert_eq!(
        refused.status().canonical_code(),
        Some(UCode::InvalidArgument)
    );
    Ok(())
}

// Forwarding and address resolution

/// A streamer sees only the trait. `?` works because every refusal is an `Error`.
fn pump(
    from: &dyn UZeroCopyByteTransport,
    to: &dyn UZeroCopyByteTransport,
    routes: &BTreeMap<RouteHandle, RouteHandle>,
) -> Result<Vec<ForwardPath>, Box<dyn Error>> {
    let mut paths = Vec::new();
    for (input, output) in routes {
        let loan = block_on(from.receive_loan(*input))?;
        let forwarded = block_on(forward_loan(loan, to, *output));
        paths.push(forwarded.map_err(|refused| refused.abandon())?);
    }
    Ok(paths)
}

fn publish(
    bus: &dyn UZeroCopyByteTransport,
    route: RouteHandle,
    header: &UAttributes,
    payload: &[u8],
) -> Result<(), up_rust::CommitError> {
    use up_rust::CommitError;
    let request = LoanRequest::new(route, header, Some(payload.len()))
        .map_err(|e| CommitError::not_exposed(e.into()))?;
    let loan = block_on(bus.reserve_loan(request)).map_err(CommitError::not_exposed)?;
    let filled = loan
        .write_all(payload)
        .map_err(|e| CommitError::not_exposed(e.abandon().into_status()))?;
    filled.commit().and_then(block_on)
}

#[test]
fn a_generic_layer_forwards_header_and_payload() -> TestResult {
    let shared = TestPool::try_new(2, 64)?;
    let a = WaitingLoanTransport::non_blocking(TransportId(1), shared.clone());
    let b = WaitingLoanTransport::non_blocking(TransportId(2), shared);
    let far = WaitingLoanTransport::non_blocking(TransportId(3), TestPool::try_new(2, 64)?);
    let (at_a, at_b, at_far) = (
        a.prepare_route(loan_setup(64)?)?,
        b.prepare_route(loan_setup(64)?)?,
        far.prepare_route(loan_setup(64)?)?,
    );
    let header = header(1, true)?;
    publish(&a, at_a, &header, b"frame")?;

    // One pool: the slot changes hands. Two pools: one copy, and the result says so.
    let adopted = pump(&a, &b, &BTreeMap::from([(at_a, at_b)]))?;
    assert_eq!(adopted, [ForwardPath::Adopted]);
    let copied = pump(&b, &far, &BTreeMap::from([(at_b, at_far)]))?;
    assert_eq!(copied.iter().map(|path| path.copies()).sum::<u32>(), 1);
    assert_eq!(a.pool().free_slots(), 2);

    let loan = block_on(far.receive_loan(at_far))?;
    assert_eq!(loan.attributes(), &header);
    assert!(loan.with_payload(|payload| payload == Some(b"frame"))?);

    // A refusal keeps the loan with the caller.
    let refused = block_on(forward_loan(loan, &a, at_far))
        .err()
        .ok_or("`a` does not know the route")?;
    assert_eq!(refused.exposure(), Exposure::NotExposed);
    let loan = refused.into_loan().ok_or("still held")?;
    assert!(loan.with_payload(|payload| payload == Some(b"frame"))?);
    loan.return_loan().map_err(|refused| refused.abandon())?;
    Ok(())
}

#[test]
fn addresses_mean_the_same_on_every_transport() -> TestResult {
    // Wildcard local authority is refused at both boundaries.
    assert_eq!(
        LocalAuthority::new(AuthorityName::wildcard()),
        Err(LocalAuthorityError::Wildcard)
    );
    assert_eq!(
        "*".parse::<LocalAuthority>(),
        Err(LocalAuthorityError::Wildcard)
    );

    // "up:/EF/3/4/0" is an entity on this device, whichever way its address is written.
    let bus = NetworkTransport::new(TransportId(1), "device1".parse()?)?;
    let any: UUri = "//*/FFFF/FFFF/FF/FFFF".parse()?;
    let (short, full, wild): (UUri, UUri, UUri) = (
        "up:/EF/3/4/0".parse()?,
        "//device1/EF/3/4/0".parse()?,
        "//*/EF/3/4/0".parse()?,
    );
    for (filter, sink) in [(&short, &full), (&full, &short)] {
        let header = UAttributes::notification(id(1), topic()?, sink.clone())?;
        block_on(bus.send(UMessage::from_parts(header, None)?))?;
        let received = block_on(bus.receive(&any, Some(filter)))?;
        assert_eq!(received.attributes().sink(), Some(sink));
    }

    // Unnamed default matches empty authority only, never a named remote device.
    let unnamed = LocalAuthority::unnamed();
    let filter_short = up_rust::MessageFilter::new(&any, Some(&short))?;
    assert!(filter_short.accepts(
        &unnamed,
        &UAttributes::notification(id(1), topic()?, short.clone())?
    ));
    assert!(!filter_short.accepts(
        &unnamed,
        &UAttributes::notification(id(2), topic()?, full.clone())?
    ));

    // Resolved alias idempotence: `/EF/3/4/0` == `//device1/EF/3/4/0`,
    // while `//*/EF/3/4/0` remains distinct.
    let listener = Arc::new(Recorder::default());
    let id_short = block_on(bus.register_listener(&any, Some(&short), listener.clone()))?;
    let id_full = block_on(bus.register_listener(&any, Some(&full), listener.clone()))?;
    let id_wild = block_on(bus.register_listener(&any, Some(&wild), listener.clone()))?;
    assert_eq!(id_short.id(), id_full.id());
    assert_ne!(id_short.id(), id_wild.id());
    block_on(id_short.unregister())?;
    block_on(id_full.unregister())?;
    block_on(id_wild.unregister())?;

    // Swapping the two addresses of a request is refused, and never sent.
    let (caller, method): (UUri, UUri) = ("/A/1/1/0".parse()?, "/B/1/1/7".parse()?);
    let request = UAttributes::request(id(2), caller.clone(), method.clone(), 1_000)?;
    assert_eq!(
        UAttributes::request(id(2), method.clone(), caller.clone(), 1_000),
        Err(up_rust::UAttributesValidationError::InvalidSource(
            up_rust::up_core::attributes::EndpointError::NotReply
        ))
    );
    let response = UAttributes::response(id(3), &request)?.with_commstatus(UCode::Ok);
    assert_eq!(response.validate(false), Ok(()));
    assert_eq!(
        (response.source(), response.sink()),
        (&method, Some(&caller))
    );
    assert_eq!(response.request_id(), Some(id(2)));
    Ok(())
}

// Transport capabilities

#[test]
fn two_capabilities_on_one_type_need_no_disambiguation() -> TestResult {
    let net = Arc::new(NetworkTransport::new(TransportId(7), "vehicle-1".parse()?)?);
    let route = net.prepare_owned_route(owned_route(1, 64)?);
    let handle = TransportHandle::new(net.transport_id())
        .with_classic(net.clone())?
        .with_owned(net.clone())?;
    assert_eq!(
        handle.capabilities(),
        [Capability::Classic, Capability::Owned]
    );

    // Every verb is a plain method call, with both traits in scope.
    let recorder = Arc::new(Recorder::default());
    let listener = block_on(net.register_listener(&topic()?, None, recorder.clone()))?;
    block_on(net.send(message(1, Some(b"classic"))?))?;
    assert_eq!(recorder.finished().len(), 1);
    block_on(listener.unregister())?;

    let frame = OwnedFrame::from(message(2, Some(b"owned"))?);
    block_on(
        block_on(net.reserve_owned(route, frame.try_payload_len()?))?
            .commit(frame)
            .map_err(|e| e.abandon())?,
    )?;
    assert_eq!(block_on(net.receive_owned(route))?.id(), id(2));

    // Listener delivery does not duplicate onto pull. Unmatched traffic is retrievable.
    assert_eq!(
        code(block_on(net.receive(&topic()?, None))),
        Some(UCode::NotFound)
    );
    let unmatched = message(3, Some(b"pull"))?;
    block_on(net.send(unmatched.clone()))?;
    assert_eq!(block_on(net.receive(&topic()?, None))?, unmatched);
    Ok(())
}

// Typed loans and durable bindings

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
struct Sample(u64);

impl UpNativeLayout for Sample {
    const LAYOUT_ID: u32 = 0x1_0007;
    const SIZE: usize = 8;
    const ALIGN: usize = 8;
    const GENERATION: u32 = 2;
    const INITIALIZED: usize = 8;
    const LITTLE_ENDIAN: bool = cfg!(target_endian = "little");
}

struct SampleCodec {
    format: WireFormatId,
    reported_written: Option<usize>,
}

impl SampleCodec {
    fn normal() -> Self {
        Self {
            format: WireFormatId(41),
            reported_written: None,
        }
    }
}

impl WireCodec for SampleCodec {
    type Message = Sample;

    fn wire_format(&self) -> WireFormatId {
        self.format
    }

    fn encode(&self, sample: &Sample, out: &mut [u8]) -> Result<usize, UStatusCode> {
        out.get_mut(..8)
            .ok_or(UCode::InvalidArgument)?
            .copy_from_slice(&sample.0.to_ne_bytes());
        Ok(self.reported_written.unwrap_or(8))
    }

    fn decode_into(&self, bytes: &[u8], out: &mut Sample) -> Result<(), UStatusCode> {
        let arr: [u8; 8] = bytes.try_into().map_err(|_| UCode::InvalidArgument)?;
        *out = Sample(u64::from_ne_bytes(arr));
        Ok(())
    }
}

fn typed_bus() -> Result<WaitingLoanTransport, UStatus> {
    Ok(WaitingLoanTransport::non_blocking(
        TransportId(91),
        TestPool::try_new(2, 64)?,
    ))
}

fn prepare_typed<'a>(
    bus: &'a WaitingLoanTransport,
    template: &UAttributes,
    format: WireFormatId,
    encoding: EncodingId,
    layout: LayoutIdentity,
) -> Result<TypedRoute<'a, WaitingLoanTransport>, UStatus> {
    let size = u32::try_from(layout.size).map_err(|_| UCode::InvalidArgument)?;
    let setup = loan_setup(size)?.with_sizing(PayloadSizing::Fixed);
    let handle = bus.prepare_typed_route(setup, template, format, layout)?;
    let binding = RouteBinding::new(handle, setup, template, format, encoding, layout)?;
    TypedRoute::try_from_binding(bus, binding)
}

fn typed_header(seq: u64, encoding: EncodingId) -> Result<UAttributes, Box<dyn Error>> {
    Ok(UAttributes::publish(id(seq), "//vehicle1/3BA/1/3/9876".parse()?)?.with_encoding(encoding))
}

#[test]
fn typed_zero_copy_multi_frame_per_frame_uuid_and_binding() -> TestResult {
    let bus = typed_bus()?;
    let template = typed_header(1, RAW)?;
    let route = prepare_typed(
        &bus,
        &template,
        WireFormatId(41),
        RAW,
        LayoutIdentity::of::<Sample>(),
    )?;
    assert_eq!(
        route.binding().admission(),
        AdmissionPath::DirectTrustedSealed
    );
    assert_eq!(route.binding().direction(), RouteDirection::Bidirectional);
    assert_eq!(route.binding().sizing(), PayloadSizing::Fixed);
    assert_eq!(route.binding().format(), WireFormatId(41));
    assert_eq!(route.binding().encoding(), RAW);
    assert_eq!(route.binding().source(), template.source());
    assert_eq!(route.binding().sink(), None);
    assert_eq!(route.binding().layout(), LayoutIdentity::of::<Sample>());

    // Multi-frame callers pass fresh headers and UUIDs to `loan_uninit`.
    let frame_a = typed_header(101, RAW)?;
    let frame_b = typed_header(102, RAW)?;
    assert_ne!(frame_a.id(), template.id());
    assert_ne!(frame_a.id(), frame_b.id());

    let codec = SampleCodec::normal();
    block_on(
        block_on(route.loan_uninit::<Sample>(&frame_a))?
            .write(&Sample(65), &codec)?
            .commit()?,
    )?;
    block_on(
        block_on(route.loan_uninit::<Sample>(&frame_b))?
            .write(&Sample(72), &codec)?
            .commit()?,
    )?;
    assert_eq!(bus.pool().free_slots(), 0);

    // Format and codec mismatches refuse BEFORE dequeuing the frame.
    let bad_codec = SampleCodec {
        format: WireFormatId(52),
        reported_written: None,
    };
    assert_eq!(
        code(block_on(route.inspect(WireFormatId(52), &codec))),
        Some(UCode::InvalidArgument)
    );
    assert_eq!(
        code(block_on(route.inspect(WireFormatId(41), &bad_codec))),
        Some(UCode::InvalidArgument)
    );
    assert_eq!(bus.pool().free_slots(), 0);

    // Inspect both frames and verify exact per-frame UUIDs and payloads survive round-trip.
    let (seen_a, val_a) = block_on(route.inspect_frame(WireFormatId(41), &codec))?;
    assert_eq!(seen_a, frame_a);
    assert_eq!(val_a, Sample(65));
    let (seen_b, val_b) = block_on(route.inspect_frame(WireFormatId(41), &codec))?;
    assert_eq!(seen_b, frame_b);
    assert_eq!(val_b, Sample(72));
    assert_eq!(bus.pool().free_slots(), 2);

    // Mismatched per-frame topic, encoding, or kind is refused BEFORE reserving any slot.
    let wrong_topic =
        UAttributes::publish(id(103), "//vehicle1/3BA/1/3/9999".parse()?)?.with_encoding(RAW);
    let wrong_enc = typed_header(104, EncodingId(99))?;
    let wrong_kind = UAttributes::notification(
        id(105),
        "//vehicle1/3BA/1/3/9876".parse()?,
        "/A/1/1/0".parse()?,
    )?
    .with_encoding(RAW);
    for bad in [&wrong_topic, &wrong_enc, &wrong_kind] {
        assert!(!route.binding().matches_header(bad));
        assert_eq!(
            code(block_on(route.loan_uninit::<Sample>(bad))),
            Some(UCode::InvalidArgument)
        );
    }
    assert_eq!(bus.pool().free_slots(), 2);

    // Direction enforcement via `RouteBinding`: SendOnly refuses inspect, ReceiveOnly refuses loan_uninit.
    let typed_dir = |dir| -> Result<TypedRoute<'_, WaitingLoanTransport>, UStatus> {
        let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, dir, 64, 8)?
            .with_sizing(PayloadSizing::Fixed);
        let binding = RouteBinding::new(
            route.binding().handle(),
            setup,
            &template,
            WireFormatId(41),
            RAW,
            LayoutIdentity::of::<Sample>(),
        )?;
        TypedRoute::try_from_binding(&bus, binding)
    };
    assert_eq!(
        code(block_on(
            typed_dir(RouteDirection::SendOnly)?.inspect(WireFormatId(41), &codec)
        )),
        Some(UCode::FailedPrecondition)
    );
    assert_eq!(
        code(block_on(
            typed_dir(RouteDirection::ReceiveOnly)?.loan_uninit::<Sample>(&frame_a)
        )),
        Some(UCode::FailedPrecondition)
    );

    // Adoption requires matching typed identity (format 42 refused; matching format 41 succeeds).
    let wrong_fmt = prepare_typed(
        &bus,
        &template,
        WireFormatId(42),
        RAW,
        LayoutIdentity::of::<Sample>(),
    )?;
    let peer = prepare_typed(
        &bus,
        &template,
        WireFormatId(41),
        RAW,
        LayoutIdentity::of::<Sample>(),
    )?;
    block_on(
        block_on(route.loan_uninit::<Sample>(&template))?
            .write(&Sample(33), &codec)?
            .commit()?,
    )?;
    let refused = block_on(bus.receive_loan(route.binding().handle()))?
        .try_adopt(&bus, wrong_fmt.binding().handle())
        .err()
        .ok_or("adoption changed format")?;
    assert_eq!(
        refused.status().canonical_code(),
        Some(UCode::FailedPrecondition)
    );
    refused
        .into_loan()
        .ok_or("lost custody")?
        .try_adopt(&bus, peer.binding().handle())
        .map_err(|err| err.abandon())?;
    assert_eq!(
        block_on(peer.inspect(WireFormatId(41), &codec))?,
        Sample(33)
    );
    assert_eq!(bus.pool().free_slots(), 2);
    Ok(())
}

#[test]
fn typed_contract_and_unpublished_drop_checks() -> TestResult {
    let bus = typed_bus()?;
    let template = typed_header(1, RAW)?;
    let frame = typed_header(2, RAW)?;
    let codec = SampleCodec::normal();

    // Layout generation mismatch precedes reservation.
    let mut bumped = LayoutIdentity::of::<Sample>();
    bumped.generation += 1;
    let route = prepare_typed(&bus, &template, WireFormatId(41), RAW, bumped)?;
    assert_eq!(
        code(block_on(route.loan_uninit::<Sample>(&frame))),
        Some(UCode::InvalidArgument)
    );
    assert_eq!(bus.pool().free_slots(), 2);

    // Mismatched encoding, non-Fixed sizing, and <64 alignment are refused before installing.
    assert_eq!(
        code(prepare_typed(
            &bus,
            &template,
            WireFormatId(41),
            EncodingId(8),
            LayoutIdentity::of::<Sample>(),
        )),
        Some(UCode::InvalidArgument)
    );
    let dummy = RouteHandle::new(TransportOrigin(1), 0, 0);
    for setup in [
        loan_setup(8)?,
        RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            32,
            8,
        )?
        .with_sizing(PayloadSizing::Fixed),
    ] {
        assert_eq!(
            code(RouteBinding::new(
                dummy,
                setup,
                &template,
                WireFormatId(41),
                RAW,
                LayoutIdentity::of::<Sample>(),
            )),
            Some(UCode::InvalidArgument)
        );
    }

    // Short written count and unpublished drops all free credit.
    let valid_route = prepare_typed(
        &bus,
        &template,
        WireFormatId(41),
        RAW,
        LayoutIdentity::of::<Sample>(),
    )?;
    let short_codec = SampleCodec {
        format: WireFormatId(41),
        reported_written: Some(4),
    };
    let slot = block_on(valid_route.loan_uninit::<Sample>(&frame))?;
    assert_eq!(
        code(slot.write(&Sample(1), &short_codec)),
        Some(UCode::InvalidArgument)
    );
    assert_eq!(bus.pool().free_slots(), 2);
    drop(valid_route.loan_uninit::<Sample>(&frame));
    let w = block_on(valid_route.loan_uninit::<Sample>(&frame))?;
    assert_eq!(bus.pool().free_slots(), 1);
    drop(w);
    block_on(valid_route.loan_uninit::<Sample>(&frame))?.abort();
    drop(block_on(valid_route.loan_uninit::<Sample>(&frame))?.write(&Sample(65), &codec)?);
    assert_eq!(bus.pool().free_slots(), 2);
    Ok(())
}

#[test]
fn decode_error_survives_failed_return_and_debt_recovery() -> TestResult {
    struct BadCodec;
    impl WireCodec for BadCodec {
        type Message = Sample;
        fn wire_format(&self) -> WireFormatId {
            WireFormatId(41)
        }
        fn encode(&self, value: &Sample, out: &mut [u8]) -> Result<usize, UStatusCode> {
            SampleCodec::normal().encode(value, out)
        }
        fn decode_into(&self, _: &[u8], _: &mut Sample) -> Result<(), UStatusCode> {
            Err(UCode::DataLoss.into())
        }
    }
    let bus = WaitingLoanTransport::with_capacity(TransportId(93), 1, 64)?;
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        64,
        8,
    )?
    .with_sizing(PayloadSizing::Fixed);
    let template = typed_header(1, RAW)?;
    let format = WireFormatId(41);
    let handle =
        bus.prepare_typed_route(setup, &template, format, LayoutIdentity::of::<Sample>())?;
    let binding = RouteBinding::new(
        handle,
        setup,
        &template,
        format,
        RAW,
        LayoutIdentity::of::<Sample>(),
    )?;
    let route = TypedRoute::try_from_binding(&bus, binding)?;
    block_on(
        block_on(route.loan_uninit::<Sample>(&typed_header(2, RAW)?))?
            .write(&Sample(21), &BadCodec)?
            .commit()?,
    )?;
    bus.set_refuse_returns(2);
    assert_eq!(
        code(block_on(route.inspect_frame(format, &BadCodec))),
        Some(UCode::DataLoss)
    );
    assert_eq!(bus.pending_returns(), 1);
    assert_eq!(bus.free_slots(), 0);
    assert_eq!(bus.service(1)?.completed, 1);
    assert_eq!(bus.free_slots(), 1);
    Ok(())
}

#[test]
fn native_abi_and_reopened_generation_are_checked_before_io() -> TestResult {
    let bus = typed_bus()?;
    let header = typed_header(1, RAW)?;
    let format = WireFormatId(41);
    let layout = LayoutIdentity::of::<Sample>().with_native_abi(0x51);
    let route = prepare_typed(&bus, &header, format, RAW, layout)?;
    let binding = route.binding();
    let old = binding.handle();
    assert_eq!(binding.native_abi(), Some(0x51));
    let codec = SampleCodec::normal();
    let write = block_on(route.loan_uninit::<Sample>(&header))?;
    assert_eq!(code(bus.close_route(old)), Some(UCode::FailedPrecondition));
    let receipt = write.write(&Sample(73), &codec)?.commit()?;
    assert!(receipt.is_committed());
    assert_eq!(receipt.cancel(), None);
    assert_eq!(code(bus.close_route(old)), Some(UCode::FailedPrecondition));
    assert_eq!(block_on(route.inspect_frame(format, &codec))?.1, Sample(73));
    bus.close_route(old)?;
    let next = prepare_typed(&bus, &header, format, RAW, layout)?;
    assert_eq!(next.binding().handle().index(), old.index());
    assert_ne!(next.binding().handle().generation(), old.generation());
    assert_eq!(code(bus.validate_binding(binding)), Some(UCode::NotFound));
    assert_eq!(
        code(block_on(route.loan_uninit::<Sample>(&header))),
        Some(UCode::NotFound)
    );
    assert_eq!(
        code(block_on(route.inspect_frame(format, &codec))),
        Some(UCode::NotFound)
    );
    bus.validate_binding(next.binding())?;
    Ok(())
}

#[test]
fn fixed_destination_refuses_absent_and_short_adoption_without_losing_credit() -> TestResult {
    let bus = typed_bus()?;
    let source = bus.prepare_route(loan_setup(8)?)?;
    let target = bus.prepare_route(loan_setup(8)?.with_sizing(PayloadSizing::Fixed))?;
    for len in [None, Some(0), Some(7), Some(8)] {
        let attrs = header(2, len.is_some())?;
        let tx = bus.try_reserve_loan(LoanRequest::new(source, &attrs, len)?)?;
        let filled = match len {
            None => tx.without_payload(),
            Some(size) => tx.write_all(&vec![0; size]),
        }
        .map_err(|e| e.abandon())?;
        block_on(filled.commit()?)?;
        let loan = block_on(bus.receive_loan(source))?;
        let adopted = loan.try_adopt(&bus, target);
        if len == Some(8) {
            adopted.map_err(|e| e.abandon())?;
            drop(block_on(bus.receive_loan(target))?);
        } else {
            let refused = adopted
                .err()
                .ok_or("short loan was accepted for adoption")?;
            let original = refused.into_loan().ok_or("missing source loan")?;
            assert_eq!(original.payload_len(), len);
            assert!(matches!(
                bus.try_receive_loan(target)?,
                up_rust::RxLoanPoll::Empty
            ));
        }
        assert_eq!(bus.pool().free_slots(), bus.pool().slot_count());
    }
    Ok(())
}

#[test]
fn native_preparation_and_binding_agree_before_installing_a_route() -> TestResult {
    let adapter = WaitingLoanTransport::with_capacity(TransportId(5), 2, 128)?;
    let header = typed_header(1, RAW)?;
    let format = WireFormatId(41);
    let base = LayoutIdentity::of::<Sample>();
    let candidate = RouteHandle::new(TransportOrigin(5), 0, 0);
    let bad_layouts = [
        base.with_native_abi(0),
        LayoutIdentity { id: 0, ..base },
        LayoutIdentity {
            generation: 0,
            ..base
        },
        LayoutIdentity {
            initialized: 7,
            ..base
        },
        LayoutIdentity {
            initialized: 9,
            ..base
        },
        LayoutIdentity {
            size: 0,
            initialized: 1,
            ..base
        },
        LayoutIdentity {
            little_endian: !base.little_endian,
            ..base
        },
        LayoutIdentity {
            pointer_width: 96 - usize::BITS,
            ..base
        },
        LayoutIdentity {
            pointer_width: 0,
            ..base
        },
        LayoutIdentity { align: 0, ..base },
        LayoutIdentity { align: 3, ..base },
        LayoutIdentity { align: 16, ..base },
        LayoutIdentity {
            size: 128,
            initialized: 128,
            align: 128,
            ..base
        },
    ];
    for layout in bad_layouts {
        let setup = loan_setup(u32::try_from(layout.size)?)?.with_sizing(PayloadSizing::Fixed);
        let invalid = Some(UCode::InvalidArgument);
        assert_eq!(
            code(adapter.prepare_typed_route(setup, &header, format, layout)),
            invalid
        );
        assert_eq!(
            code(RouteBinding::new(
                candidate, setup, &header, format, RAW, layout
            )),
            invalid
        );
        assert_eq!(adapter.free_slots(), 2);
    }
    for (index, align) in [1, 2, 4, 8, 16, 32, 64].into_iter().enumerate() {
        let size = 8.max(align);
        let layout = LayoutIdentity {
            align,
            size,
            initialized: size,
            ..base
        };
        let setup = loan_setup(u32::try_from(size)?)?.with_sizing(PayloadSizing::Fixed);
        let handle = adapter.prepare_typed_route(setup, &header, format, layout)?;
        assert_eq!(handle.index(), u32::try_from(index)?);
        adapter.validate_binding(&RouteBinding::new(
            handle, setup, &header, format, RAW, layout,
        )?)?;
    }
    for extent in [0x7fff_ffc0, 0x8000_0000, 0x8000_0040, 0xffff_ffc0] {
        let setup = loan_setup(extent)?.with_sizing(PayloadSizing::Fixed);
        let size = usize::try_from(extent)?;
        let layout = LayoutIdentity {
            size,
            initialized: size,
            align: 64,
            ..base
        };
        let binding = RouteBinding::new(candidate, setup, &header, format, RAW, layout);
        if usize::BITS == 32 && extent >= 0x8000_0000 {
            assert_eq!(code(binding), Some(UCode::InvalidArgument));
        } else {
            assert_eq!(binding?.layout(), layout);
        }
    }
    assert_eq!(adapter.free_slots(), 2);
    Ok(())
}

fn check_live_native_peers<B: UZeroCopyByteTransport>(
    bus: &B,
    route: &TypedRoute<'_, B>,
    free: impl Fn() -> usize,
) -> TestResult {
    let bound = route.binding();
    let handle = bound.handle();
    let layout = bound.layout();
    let header = typed_header(2, RAW)?;
    let format = bound.format();
    let codec = SampleCodec::normal();
    assert_eq!(free(), 2);
    let write = block_on(route.loan_uninit::<Sample>(&header))?;
    block_on(write.write(&Sample(73), &codec)?.commit()?)?;
    assert_eq!(free(), 1);
    let bind = |h, attrs, peer| {
        let binding = RouteBinding::new(h, bound.setup(), attrs, format, RAW, peer)?;
        TypedRoute::try_from_binding(bus, binding)
    };
    for native_abi in [None, Some(0), Some(17), Some(18)] {
        let peer = LayoutIdentity {
            native_abi,
            ..layout
        };
        let other = bind(handle, &header, peer);
        if native_abi == layout.native_abi {
            assert_eq!(other?.binding().layout(), layout);
        } else {
            assert_eq!(code(other), Some(UCode::InvalidArgument));
        }
        assert_eq!(free(), 1);
    }
    for peer in [
        LayoutIdentity {
            generation: layout.generation + 1,
            ..layout
        },
        LayoutIdentity {
            id: layout.id + 1,
            ..layout
        },
    ] {
        assert_eq!(
            code(bind(handle, &header, peer)),
            Some(UCode::InvalidArgument)
        );
        assert_eq!(free(), 1);
    }
    let foreign =
        UAttributes::publish(id(3), "//vehicle2/3BA/1/3/9876".parse()?)?.with_encoding(RAW);
    assert_eq!(
        code(bind(handle, &foreign, layout)),
        Some(UCode::InvalidArgument)
    );
    assert_eq!(
        code(block_on(route.loan_uninit::<Sample>(&foreign))),
        Some(UCode::InvalidArgument)
    );
    for stale in [
        RouteHandle::new(handle.origin(), handle.index(), handle.generation() + 1),
        RouteHandle::new(TransportOrigin(0), handle.index(), handle.generation()),
    ] {
        assert_eq!(code(bind(stale, &header, layout)), Some(UCode::NotFound));
    }
    assert_eq!(free(), 1);
    // A matching peer still gets the original header and value exactly once.
    let matching = bind(handle, &header, layout)?;
    assert_eq!(
        block_on(matching.inspect_frame(format, &codec))?,
        (header, Sample(73))
    );
    assert_eq!(free(), 2);
    Ok(())
}

#[test]
fn native_peer_agreement_precedes_charge_and_dequeue_on_both_transports() -> TestResult {
    let adapter = WaitingLoanTransport::with_capacity(TransportId(5), 2, 64)?;
    let header = typed_header(1, RAW)?;
    let format = WireFormatId(41);
    for native_abi in [None, Some(17), Some(18)] {
        let layout = LayoutIdentity {
            native_abi,
            ..LayoutIdentity::of::<Sample>()
        };
        let setup = loan_setup(8)?.with_sizing(PayloadSizing::Fixed);
        let handle = adapter.prepare_typed_route(setup, &header, format, layout)?;
        let binding = RouteBinding::new(handle, setup, &header, format, RAW, layout)?;
        let external = TypedRoute::try_from_binding(&adapter, binding)?;
        check_live_native_peers(&adapter, &external, || adapter.free_slots())?;
        assert_eq!(adapter.queued(handle), 0);
        assert_eq!(adapter.aborts(), 0);
    }
    Ok(())
}
