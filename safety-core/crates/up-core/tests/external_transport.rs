// SPDX-License-Identifier: Apache-2.0
//! A zero-copy transport written outside `up-core`, with public items only.
//!
//! [`Pool`] works like a shared-memory transport: it writes the encoded
//! metadata into the slot when the slot is loaned, reads it back on receive,
//! and reclaims returned slots later, in `service`. [`contract`] then holds
//! `Pool` and `Loopback` to the same rules through the trait alone.
// A test transport: an overflow should stop the test.
#![allow(clippy::arithmetic_side_effects)]

use core::error::Error;
use std::collections::VecDeque;
use up_core::{
    deliver_copy, encode_checked, publish_copy, write_at, write_checked, AdmissionPath,
    CommitRefused, DrainMark, EncodingId, Exposure, FrameMeta, Loopback, PayloadSizing,
    RouteDirection, RouteHandle, RouteSetup, RxCopy, RxLease, RxPoll, ServiceReport, TopicAddress,
    TransportOrigin, TxReservation, UAttributes, UAttributesRef, UCode, UMessageType, UNativeWire,
    USerializedWire, UStatusCode, UUri, UZeroCopyTransportCore, WireFormatId, UUID,
};

type Outcome = Result<(), Box<dyn Error>>;
type Header = UAttributes<TOKEN, 128>;
type Frame = FrameMeta<TOKEN, 128>;

const TOKEN: usize = 16;
const SLOT_LEN: usize = 256;
const SLOTS: usize = 3;

fn ok<T, E: core::fmt::Display>(result: Result<T, E>) -> Result<T, Box<dyn Error>> {
    result.map_err(|error| error.to_string().into())
}

// A zero status here would be a bug in the test transport itself.
#[expect(
    clippy::expect_used,
    reason = "assert the test transport's own invariant"
)]
fn checked_error(status: UStatusCode, exposure: Exposure) -> CommitRefused {
    CommitRefused::new(status, exposure).expect("test transport refused with OK")
}

fn pre_fill(status: UStatusCode) -> CommitRefused {
    checked_error(status, Exposure::NotExposed)
}

fn refused<T>(code: UCode) -> Result<T, UStatusCode> {
    Err(code.into())
}

// --- A metadata codec of this crate's own ----------------------------------

/// Kind, identifier, encoding, then a length-prefixed source and an optional sink URI.
/// `mask` stands for a format difference: two codecs share no bytes, and
/// nothing may look at the format number to tell them apart.
#[derive(Clone, Copy)]
struct Compact {
    format: WireFormatId,
    mask: u8,
}

const PLAIN: Compact = Compact {
    format: WireFormatId(0x7001),
    mask: 0,
};
const MASKED: Compact = Compact {
    format: WireFormatId(3),
    mask: 0x5A,
};

impl USerializedWire for Compact {
    type Message = Header;

    fn wire_format(&self) -> WireFormatId {
        self.format
    }

    fn encode(&self, header: &Header, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let view = header.as_attributes_ref();
        let supported = UAttributesRef {
            kind: Some(UMessageType::Publish),
            id: view.id,
            source: view.source,
            sink: view.sink,
            encoding: view.encoding,
            ..UAttributesRef::empty()
        };
        if view != supported || view.id.is_none() {
            return refused(UCode::InvalidArgument);
        }
        let mut bytes = Vec::new();
        bytes.push(u8::try_from(header.kind().map_or(0, UMessageType::to_i32)).unwrap_or(0));
        bytes.extend(header.id().map_or([0; 16], |id| id.to_be_bytes()));
        let encoding = header.encoding().map_or(0, |id| u32::from(id.0) + 1);
        bytes.extend(encoding.to_be_bytes());
        let source = header.source().ok_or(UCode::InvalidArgument)?.to_string();
        bytes.push(u8::try_from(source.len()).map_err(|_| UCode::OutOfRange)?);
        bytes.extend(source.as_bytes());
        if let Some(sink) = header.sink() {
            bytes.extend(sink.to_string().as_bytes());
        }
        // The last check comes before the first write.
        let room = out.get_mut(..bytes.len()).ok_or(UCode::ResourceExhausted)?;
        for (to, from) in room.iter_mut().zip(&bytes) {
            *to = from ^ self.mask;
        }
        Ok(bytes.len())
    }

    fn decode(&self, input: &[u8]) -> Result<Header, UStatusCode> {
        let bytes: Vec<u8> = input.iter().map(|byte| byte ^ self.mask).collect();
        let bad = UStatusCode::from(UCode::InvalidArgument);
        let kind = i32::from(*bytes.first().ok_or(bad)?);
        let id: [u8; 16] = bytes
            .get(1..17)
            .and_then(|b| b.try_into().ok())
            .ok_or(bad)?;
        let encoding: [u8; 4] = bytes
            .get(17..21)
            .and_then(|b| b.try_into().ok())
            .ok_or(bad)?;
        let source_len = usize::from(*bytes.get(21).ok_or(bad)?);
        let (source, tail) = bytes
            .get(22..)
            .and_then(|b| b.split_at_checked(source_len))
            .ok_or(bad)?;
        let source = UUri::parse(source).map_err(|_| bad)?;
        let sink = match tail {
            [] => None,
            bytes => Some(UUri::parse(bytes).map_err(|_| bad)?),
        };
        let header = UAttributesRef {
            kind: UMessageType::from_i32(kind).map_err(|_| bad)?,
            id: Some(UUID::from_be_bytes(id)),
            source: Some(&source),
            sink: sink.as_ref(),
            encoding: match u32::from_be_bytes(encoding).checked_sub(1) {
                Some(number) => Some(EncodingId::from_u32(number).map_err(|_| bad)?),
                None => None,
            },
            ..UAttributesRef::empty()
        };
        UAttributes::from_ref(&header).map_err(|_| bad)
    }
}

// --- The transport ---------------------------------------------------------

/// What happens to the next commit.
#[derive(Clone, Copy)]
enum Link {
    Up,
    Down,
    AckLost,
    BadPoll,
    BadView,
    BadMetadata,
}

enum State {
    Free,
    /// Loaned to a sender.
    Writing {
        route: RouteHandle,
        frame: Frame,
    },
    /// In the queue.
    Queued {
        payload_len: Option<u32>,
    },
    /// Loaned to a receiver.
    Reading {
        frame: Frame,
    },
    /// Returned, but not reclaimed yet.
    Returned,
}

// The first field starts at offset zero and every vector element has this alignment.
#[repr(C, align(64))]
struct Slot {
    bytes: [u8; SLOT_LEN],
    generation: u64,
    state: State,
    /// Where the payload starts, fixed when the slot is loaned.
    offset: usize,
    metadata_len: usize,
}

/// The message ID and payload length may change between uses of a route.
struct Prepared {
    setup: RouteSetup,
    format: WireFormatId,
    source: UUri,
    sink: Option<UUri>,
}

impl Prepared {
    fn check(&self, frame: &Frame) -> Result<(), UStatusCode> {
        if self.format != frame.wire_format()
            || Some(&self.source) != frame.attributes().source()
            || self.sink.as_ref() != frame.attributes().sink()
        {
            return refused(UCode::InvalidArgument);
        }
        Ok(())
    }
}

struct Pool<C> {
    origin: TransportOrigin,
    codec: C,
    slots: Vec<Slot>,
    /// Slot indexes in commit order, each with its route.
    queue: VecDeque<(RouteHandle, usize, u64)>,
    next_sequence: u64,
    /// An open route's setup, or `None` once it is closed.
    routes: Vec<Option<Prepared>>,
    max_loans: usize,
    max_bad_samples: usize,
    link: Link,
}

impl<C: USerializedWire<Message = Header>> Pool<C> {
    fn new(origin: TransportOrigin, codec: C) -> Self {
        let slot = || Slot {
            generation: 0,
            state: State::Free,
            offset: 0,
            metadata_len: 0,
            bytes: [0; SLOT_LEN],
        };
        Pool {
            origin,
            codec,
            slots: (0..SLOTS).map(|_| slot()).collect(),
            queue: VecDeque::new(),
            next_sequence: 0,
            routes: Vec::new(),
            max_loans: 2,
            max_bad_samples: 2,
            link: Link::Up,
        }
    }

    fn prepared(&self, route: RouteHandle) -> Result<&Prepared, UStatusCode> {
        let known = route.origin() == self.origin && route.generation() == 0;
        match self.routes.get(route.index() as usize) {
            Some(Some(prepared)) if known => Ok(prepared),
            _ => refused(UCode::NotFound),
        }
    }

    /// Every field of a token is checked, because anyone can issue one.
    fn slot(&self, origin: TransportOrigin, slot: u32, generation: u64) -> Option<&Slot> {
        let slot = self.slots.get(slot as usize)?;
        (origin == self.origin && generation == slot.generation).then_some(slot)
    }

    fn writer(&self, tx: &TxReservation) -> Option<&Slot> {
        let slot = self.slot(tx.origin(), tx.slot(), tx.generation())?;
        let State::Writing { frame, .. } = &slot.state else {
            return None;
        };
        (tx.capacity() == frame.payload_len().unwrap_or(0)).then_some(slot)
    }

    fn reclaim(slot: &mut Slot) {
        slot.bytes = [0; SLOT_LEN];
        slot.generation += 1;
        slot.state = State::Free;
    }

    /// Damage the encoded metadata of everything in the queue.
    fn corrupt_queued(&mut self) {
        for (_, index, _) in &self.queue {
            if let Some(slot) = self.slots.get_mut(*index) {
                slot.bytes = [0xFF; SLOT_LEN];
            }
        }
    }

    fn loans(&self) -> usize {
        let held = |slot: &&Slot| matches!(slot.state, State::Reading { .. });
        self.slots.iter().filter(held).count()
    }
}

impl<C: USerializedWire<Message = Header>> UZeroCopyTransportCore<TOKEN, 128> for Pool<C> {
    fn prepare_loan_route(
        &mut self,
        metadata: &Frame,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        let source = metadata
            .attributes()
            .source()
            .ok_or(UCode::InvalidArgument)?;
        let sink = metadata.attributes().sink();
        if !source.is_valid()
            || !source.is_concrete()
            || sink.is_some_and(|s| !s.is_valid())
            || metadata.wire_format() != self.codec.wire_format()
        {
            return refused(UCode::InvalidArgument);
        }
        if setup.align() > 64 || setup.max_payload_len() as usize > SLOT_LEN / 2 {
            return refused(UCode::ResourceExhausted);
        }
        let index = u32::try_from(self.routes.len()).map_err(|_| UCode::ResourceExhausted)?;
        self.routes.push(Some(Prepared {
            setup,
            format: metadata.wire_format(),
            source: source.clone(),
            sink: sink.cloned(),
        }));
        Ok(RouteHandle::new(self.origin, index, 0))
    }

    fn close_route(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        let known = route.origin() == self.origin && route.generation() == 0;
        match self.routes.get_mut(route.index() as usize) {
            Some(entry) if known => *entry = None,
            _ => return refused(UCode::NotFound),
        }
        for (_, index, _) in self.queue.iter().filter(|(queued, _, _)| *queued == route) {
            if let Some(slot) = self.slots.get_mut(*index) {
                slot.state = State::Returned;
            }
        }
        self.queue.retain(|(queued, _, _)| *queued != route);
        Ok(())
    }

    fn admission(&self, route: RouteHandle) -> Result<AdmissionPath, UStatusCode> {
        self.prepared(route).map(|entry| entry.setup.path())
    }

    fn reserve_loan(
        &mut self,
        route: RouteHandle,
        frame: &Frame,
    ) -> Result<TxReservation, UStatusCode> {
        let entry = self.prepared(route)?;
        let setup = entry.setup;
        if !setup.direction().allows_send() {
            return refused(UCode::FailedPrecondition);
        }
        entry.check(frame)?;
        let len = frame.payload_len().unwrap_or(0);
        if frame.wire_format() != self.codec.wire_format() {
            return refused(UCode::InvalidArgument);
        }
        frame.validate_for_send()?;
        if len > setup.max_payload_len() {
            return refused(UCode::InvalidArgument);
        }
        let snapshot = Frame::for_len(
            &frame.attributes().as_attributes_ref(),
            frame.payload_len().map(|n| n as usize),
            frame.wire_format(),
        )?;
        let free = |slot: &Slot| matches!(slot.state, State::Free);
        let index = self
            .slots
            .iter()
            .position(free)
            .ok_or(UCode::ResourceExhausted)?;
        let slot = self.slots.get_mut(index).ok_or(UCode::Internal)?;

        // The header is known here, so the payload offset is fixed now.
        let mut encoded = [0; SLOT_LEN];
        let metadata_len = encode_checked(&self.codec, frame.attributes(), &mut encoded)?;
        let offset = metadata_len.next_multiple_of(setup.align() as usize);
        let limit = setup
            .max_metadata_len()
            .map_or(SLOT_LEN, |len| len as usize);
        if metadata_len > limit || offset + len as usize > SLOT_LEN {
            return refused(UCode::InvalidArgument);
        }
        slot.bytes = encoded;
        slot.offset = offset;
        slot.metadata_len = metadata_len;
        slot.state = State::Writing {
            route,
            frame: snapshot,
        };
        let index = u32::try_from(index).map_err(|_| UCode::Internal)?;
        Ok(TxReservation::issue(
            self.origin,
            index,
            slot.generation,
            len,
        ))
    }

    fn slot_mut(&mut self, tx: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        let stale = UCode::FailedPrecondition;
        self.writer(tx).ok_or(stale)?;
        let slot = self.slots.get_mut(tx.slot() as usize).ok_or(stale)?;
        let State::Writing { frame, .. } = &slot.state else {
            return refused(stale);
        };
        // The slot's own record decides the length, not the token.
        let end = slot.offset + frame.payload_len().unwrap_or(0) as usize;
        Ok(slot
            .bytes
            .get_mut(slot.offset..end)
            .ok_or(UCode::Internal)?)
    }

    fn commit_loan(
        &mut self,
        tx: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused> {
        let not_exposed = |code: UCode| pre_fill(code.into());
        if tx.origin() != self.origin {
            return Err(CommitRefused::rejected(self.origin, tx));
        }
        let stale = || not_exposed(UCode::FailedPrecondition);
        let link = self.link;
        let State::Writing { route, frame } = &self.writer(&tx).ok_or_else(stale)?.state else {
            return Err(stale());
        };
        let route = *route;
        let setup = self
            .prepared(route)
            .and_then(|entry| entry.check(frame).map(|()| entry.setup));
        let index = tx.slot() as usize;
        let slot = self.slots.get_mut(index).ok_or_else(stale)?;
        let admitted = {
            let State::Writing { frame, .. } = &mut slot.state else {
                return Err(stale());
            };
            setup.and_then(|s| {
                frame
                    .validate_for_send()
                    .and_then(|()| frame.record_written(s.sizing(), written))
            })
        };
        if let Err(refusal) = admitted {
            Self::reclaim(slot);
            return Err(pre_fill(refusal));
        }
        if matches!(link, Link::Down) {
            Self::reclaim(slot);
            return Err(not_exposed(UCode::Unavailable));
        }
        let Some(next) = self.next_sequence.checked_add(1) else {
            Self::reclaim(slot);
            return Err(not_exposed(UCode::ResourceExhausted));
        };
        slot.state = State::Queued {
            payload_len: written,
        };
        self.queue.push_back((route, index, self.next_sequence));
        self.next_sequence = next;
        match link {
            Link::AckLost => Err(checked_error(UCode::Unknown.into(), Exposure::Uncertain)),
            _ => Ok(()),
        }
    }

    fn abort_loan(&mut self, tx: TxReservation) -> Result<(), CommitRefused> {
        if self.writer(&tx).is_none() {
            return Err(CommitRefused::rejected(self.origin, tx));
        }
        let slot = self.slots.get_mut(tx.slot() as usize);
        Self::reclaim(slot.ok_or_else(|| pre_fill(UCode::Internal.into()))?);
        Ok(())
    }

    /// Commits at or after this exclusive frontier belong to the next drain.
    fn loan_drain_mark(&self) -> DrainMark {
        DrainMark(self.next_sequence)
    }

    fn try_receive_loan(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<RxPoll, UStatusCode> {
        if matches!(self.link, Link::BadPoll) {
            return Err(UCode::Ok.into());
        }
        if !self.prepared(route)?.setup.direction().allows_receive() {
            return refused(UCode::FailedPrecondition);
        }
        if self.loans() >= self.max_loans {
            return refused(UCode::ResourceExhausted);
        }
        for _ in 0..self.max_bad_samples {
            let Some(at) = self
                .queue
                .iter()
                .position(|(queued, _, seq)| *queued == route && *seq < mark.0)
            else {
                return Ok(RxPoll::Empty);
            };
            let (_, index, _) = self.queue.remove(at).ok_or(UCode::Internal)?;
            let slot = self.slots.get(index).ok_or(UCode::Internal)?;
            let State::Queued { payload_len } = slot.state else {
                return refused(UCode::Internal);
            };
            // The receiver trusts nothing but the slot, so it decodes the header.
            let encoded = slot.bytes.get(..slot.metadata_len).ok_or(UCode::Internal)?;
            let len = payload_len.map(|len| len as usize);
            let frame = self.codec.decode(encoded).and_then(|header| {
                let frame = Frame::from_attributes(header, len, self.codec.wire_format())?;
                self.prepared(route)?.check(&frame)?;
                frame.validate_for_send()?;
                Ok(frame)
            });
            let slot = self.slots.get_mut(index).ok_or(UCode::Internal)?;
            match frame {
                Ok(frame) => {
                    slot.state = State::Reading { frame };
                    let index = u32::try_from(index).map_err(|_| UCode::Internal)?;
                    return Ok(RxPoll::Frame(RxLease::issue(
                        self.origin,
                        index,
                        slot.generation,
                    )));
                }
                Err(_) => slot.state = State::Returned,
            }
        }
        Ok(RxPoll::WorkLimit)
    }

    fn view(&self, loan: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        if matches!(self.link, Link::BadView) {
            return Err(UCode::Ok.into());
        }
        let frame = self.lease_meta(loan)?;
        let slot = self.slot(loan.origin(), loan.slot(), loan.generation());
        let slot = slot.ok_or(UCode::FailedPrecondition)?;
        match frame.payload_len() {
            Some(len) => {
                let bytes = slot.bytes.get(slot.offset..slot.offset + len as usize);
                Ok(Some(bytes.ok_or(UCode::Internal)?))
            }
            None => Ok(None),
        }
    }

    fn lease_meta(&self, loan: &RxLease) -> Result<&Frame, UStatusCode> {
        if matches!(self.link, Link::BadMetadata) {
            return Err(UCode::Ok.into());
        }
        match self.slot(loan.origin(), loan.slot(), loan.generation()) {
            Some(Slot {
                state: State::Reading { frame },
                ..
            }) => Ok(frame),
            _ => refused(UCode::FailedPrecondition),
        }
    }

    fn return_loan(&mut self, loan: RxLease) -> Result<(), up_core::ReturnRefused> {
        if self.lease_meta(&loan).is_err() {
            return Err(up_core::ReturnRefused::rejected(self.origin, loan));
        }
        let slot = self.slots.get_mut(loan.slot() as usize);
        slot.ok_or_else(|| up_core::ReturnRefused::consumed(UCode::Internal.into()))?
            .state = State::Returned;
        Ok(())
    }

    fn service(&mut self, work_limit: u32) -> Result<ServiceReport, UStatusCode> {
        let mut report = ServiceReport {
            completed: 0,
            faulted: 0,
            more_work: false,
        };
        for slot in &mut self.slots {
            if matches!(slot.state, State::Returned) {
                if report.completed == work_limit {
                    report.more_work = true;
                    break;
                }
                Self::reclaim(slot);
                report.completed += 1;
            }
        }
        Ok(report)
    }
}

// --- What every zero-copy transport must do --------------------------------

fn topic() -> Result<UUri, Box<dyn Error>> {
    Ok("//vehicle-1/10AB/1/1/8001".parse()?)
}

/// A frame of `len` bytes. No payload is needed to describe it.
fn frame(topic: &UUri, len: Option<usize>, format: WireFormatId) -> Result<Frame, Box<dyn Error>> {
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    let mut header = UAttributesRef::publish(id, TopicAddress::new(topic)?)?;
    header.encoding = len.map(|_| EncodingId(1));
    header.validate(len.is_some())?;
    Ok(FrameMeta::for_len(&header, len, format)?)
}

fn both_ways(max_payload_len: u32) -> Result<RouteSetup, UStatusCode> {
    let path = AdmissionPath::DirectTrustedSealed;
    RouteSetup::new(path, RouteDirection::Bidirectional, 8, max_payload_len)
}

fn loan<T: UZeroCopyTransportCore<TOKEN, 128>>(
    bus: &mut T,
    route: RouteHandle,
) -> Result<RxLease, Box<dyn Error>> {
    let mark = bus.loan_drain_mark();
    match bus.try_receive_loan(route, mark)? {
        RxPoll::Frame(loan) => Ok(loan),
        other => Err(format!("no frame: {other:?}").into()),
    }
}

/// Free every slot that can be freed, knowing only the trait.
fn settle<T: UZeroCopyTransportCore<TOKEN, 128>>(bus: &mut T) -> Result<(), UStatusCode> {
    while bus.service(1)?.more_work {}
    Ok(())
}

fn addressed(
    source: &UUri,
    sink: Option<&UUri>,
    format: WireFormatId,
    serial: u64,
) -> Result<Frame, Box<dyn Error>> {
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0000 | serial);
    let mut header = UAttributesRef::publish(id, TopicAddress::new(source)?)?;
    header.sink = sink;
    header.encoding = Some(EncodingId(1));
    header.validate(true)?;
    Ok(Frame::for_len(&header, Some(4), format)?)
}

/// Measure credit through the trait. All writers must remain live at saturation.
fn endpoint_contract<T: UZeroCopyTransportCore<TOKEN, 128>>(
    bus: &mut T,
    format: WireFormatId,
) -> Outcome {
    let source = topic()?;
    let other: UUri = "//vehicle-2/10AB/1/1/8001".parse()?;
    let sink: UUri = "//first/FFFF/FFFF/FF/FFFF".parse()?;
    let second: UUri = "//second/FFFF/FFFF/FF/FFFF".parse()?;
    for (bound, offered, destination) in [
        (None, &other, None),
        (None, &source, Some(&sink)),
        (Some(&sink), &source, None),
        (Some(&sink), &source, Some(&second)),
    ] {
        let template = addressed(&source, bound, format, 1)?;
        let wrong = addressed(offered, destination, format, 1)?;
        let route = bus.prepare_loan_route(&template, both_ways(32)?)?;
        let mut held = Vec::new();
        for serial in [2, 3] {
            if serial == 3 {
                for _ in 0..SLOTS {
                    let tx = bus.reserve_loan(route, &template)?;
                    write_at(bus, &tx, 0, b"held")?;
                    held.push(tx);
                }
                assert_eq!(
                    bus.reserve_loan(route, &template),
                    refused(UCode::ResourceExhausted)
                );
            }
            assert_eq!(
                bus.reserve_loan(route, &wrong),
                refused(UCode::InvalidArgument)
            );
            assert_eq!(
                publish_copy(bus, route, &wrong, Some(b"lane")),
                Err(pre_fill(UCode::InvalidArgument.into()))
            );
            assert_eq!(
                bus.try_receive_loan(route, bus.loan_drain_mark())?,
                RxPoll::Empty
            );
            // Exactly the original number of free credits, before servicing anything.
            for _ in held.len()..SLOTS {
                let tx = bus.reserve_loan(route, &template)?;
                write_at(bus, &tx, 0, b"held")?;
                held.push(tx);
            }
            assert_eq!(
                bus.reserve_loan(route, &template),
                refused(UCode::ResourceExhausted)
            );
            for tx in held.drain(..) {
                assert_eq!(bus.slot_mut(&tx)?, b"held");
                ok(bus.abort_loan(tx))?;
            }
            let retry = addressed(&source, bound, format, serial)?;
            ok(publish_copy(bus, route, &retry, Some(b"lane")))?;
            let rx = loan(bus, route)?;
            assert_eq!(bus.lease_meta(&rx)?, &retry);
            assert_eq!(bus.view(&rx)?, Some(&b"lane"[..]));
            ok(bus.return_loan(rx))?;
            assert_eq!(
                bus.try_receive_loan(route, bus.loan_drain_mark())?,
                RxPoll::Empty
            );
            settle(bus)?;
        }
        bus.close_route(route)?;
    }
    Ok(())
}

#[test]
fn a_valid_but_misrouted_decoded_frame_is_discarded() -> Outcome {
    let source = topic()?;
    let other: UUri = "//vehicle-2/10AB/1/1/8001".parse()?;
    let sink: UUri = "//first/FFFF/FFFF/FF/FFFF".parse()?;
    for codec in [PLAIN, MASKED] {
        let mut bus = Pool::new(ONE, codec);
        let template = addressed(&source, None, codec.format, 1)?;
        let route = bus.prepare_loan_route(&template, both_ways(32)?)?;
        for wrong in [
            addressed(&other, None, codec.format, 1)?,
            addressed(&source, Some(&sink), codec.format, 1)?,
        ] {
            ok(publish_copy(&mut bus, route, &template, Some(b"lane")))?;
            let (_, i, _) = *bus.queue.front().ok_or("missing publication")?;
            let slot = bus.slots.get_mut(i).ok_or("missing slot")?;
            slot.metadata_len = codec.encode(wrong.attributes(), &mut slot.bytes)?;
            let decoded = codec.decode(slot.bytes.get(..slot.metadata_len).ok_or("length")?)?;
            assert_eq!(decoded, *wrong.attributes());
            decoded.validate(true)?;
            assert_eq!(
                bus.try_receive_loan(route, bus.loan_drain_mark())?,
                RxPoll::Empty
            );
            assert_eq!(bus.loans(), 0);
            assert_eq!(bus.service(1)?.completed, 1);
        }
    }
    Ok(())
}

/// The rules of the trait, for two fresh instances with different origins.
fn contract<T: UZeroCopyTransportCore<TOKEN, 128>>(
    bus: &mut T,
    other: &mut T,
    format: WireFormatId,
) -> Outcome {
    let topic = topic()?;
    let frame = |len| frame(&topic, len, format);
    let four = frame(Some(4))?;
    let a = bus.prepare_loan_route(&four, both_ways(32)?)?;
    let b = bus.prepare_loan_route(&four, both_ways(32)?)?;
    let foreign = other.prepare_loan_route(&four, both_ways(32)?)?;

    // Tokens name their issuer. Both tables have slot 0 at generation 0.
    let (mine, theirs) = (
        bus.reserve_loan(a, &four)?,
        other.reserve_loan(foreign, &four)?,
    );
    assert_eq!(
        (mine.slot(), mine.generation()),
        (theirs.slot(), theirs.generation())
    );
    assert!(mine != theirs);
    let stale = UStatusCode::from(UCode::FailedPrecondition);
    for capacity in [0, 3, 5] {
        let forged =
            || TxReservation::issue(mine.origin(), mine.slot(), mine.generation(), capacity);
        assert_eq!(bus.slot_mut(&forged()), Err(stale));
        assert_eq!(bus.commit_loan(forged(), Some(4)), Err(pre_fill(stale)));
        assert_eq!(bus.abort_loan(forged()), Err(pre_fill(stale)));
        assert_eq!(bus.slot_mut(&mine)?, [0; 4]);
    }
    assert_eq!(bus.slot_mut(&theirs), Err(stale));
    assert_eq!(other.slot_mut(&mine), Err(stale));
    let refused_commit = bus
        .commit_loan(theirs, Some(4))
        .err()
        .ok_or("foreign commit")?;
    let refused_abort = other.abort_loan(mine).err().ok_or("foreign abort")?;
    assert_eq!(refused_commit.status(), stale);
    assert_eq!(refused_abort.status(), stale);
    assert_eq!(bus.reserve_loan(foreign, &four), refused(UCode::NotFound));
    let mine = refused_abort.into_reservation().ok_or("lost writer")?;
    let theirs = refused_commit.into_reservation().ok_or("lost writer")?;
    ok(bus.commit_loan(mine, Some(4)))?;
    ok(other.abort_loan(theirs))?;
    let held = loan(bus, a)?;
    let refused_return = other.return_loan(held).err().ok_or("foreign return")?;
    assert_eq!(refused_return.status(), stale);
    ok(bus.return_loan(refused_return.into_loan().ok_or("lost reader")?))?;
    settle(bus)?;
    settle(other)?;
    for (issuer, handle) in [(&mut *bus, a), (&mut *other, foreign)] {
        let fresh = issuer.reserve_loan(handle, &four)?;
        assert_eq!((fresh.slot(), fresh.generation()), (0, 1));
        ok(issuer.abort_loan(fresh))?;
    }

    // No byte of an earlier frame is visible, on any route or after an abort.
    let full = frame(Some(32))?;
    for committed in [true, false] {
        let tx = bus.reserve_loan(a, &full)?;
        bus.slot_mut(&tx)?.fill(0xA5);
        if committed {
            ok(bus.commit_loan(tx, Some(32)))?;
            let rx = loan(bus, a)?;
            assert_eq!(bus.view(&rx)?, Some(&[0xA5; 32][..]));
            ok(bus.return_loan(rx))?;
        } else {
            ok(bus.abort_loan(tx))?;
        }
        settle(bus)?;
        for _ in 0..SLOTS {
            let tx = bus.reserve_loan(b, &four)?;
            assert_eq!(tx.capacity(), 4);
            assert_eq!(bus.slot_mut(&tx)?, [0; 4]);
            ok(bus.commit_loan(tx, Some(4)))?;
            let rx = loan(bus, b)?;
            assert_eq!(bus.view(&rx)?, Some(&[0; 4][..]));
            ok(bus.return_loan(rx))?;
            settle(bus)?;
        }
    }

    // Absent, empty and one zero byte are three results.
    for payload in [None, Some(&[][..]), Some(&[0][..])] {
        let sent = frame(payload.map(<[u8]>::len))?;
        let expected = sent.payload_len();
        ok(publish_copy(bus, a, &sent, payload))?;
        let rx = loan(bus, a)?;
        assert_eq!(bus.view(&rx)?, payload);
        assert_eq!(bus.lease_meta(&rx)?, &sent);
        ok(bus.return_loan(rx))?;

        ok(publish_copy(bus, a, &sent, payload))?;
        let (mut received, mut out, mark) = (frame(Some(32))?, [0xEE; 32], bus.loan_drain_mark());
        let copied = ok(deliver_copy(bus, a, mark, &mut received, &mut out))?;
        assert_eq!(
            copied,
            RxCopy::Frame {
                payload_len: expected
            }
        );
        assert!(received == sent);
        assert_eq!(out.get(1), Some(&0xEE));
        settle(bus)?;
    }

    // A shorter payload may be written, and the receiver learns its length.
    let tx = bus.reserve_loan(a, &four)?;
    write_at(bus, &tx, 0, b"ab")?;
    assert_eq!(write_at(bus, &tx, 3, b"cd"), refused(UCode::OutOfRange));
    ok(bus.commit_loan(tx, Some(2)))?;
    let rx = loan(bus, a)?;
    assert_eq!(bus.view(&rx)?, Some(&b"ab"[..]));
    assert_eq!(bus.lease_meta(&rx)?.payload_len(), Some(2));
    ok(bus.return_loan(rx))?;
    settle(bus)?;
    let bad = || pre_fill(UCode::InvalidArgument.into());
    for written in [Some(5), None] {
        let tx = bus.reserve_loan(a, &four)?;
        assert_eq!(bus.commit_loan(tx, written), Err(bad()));
    }
    let fixed = both_ways(32)?.with_sizing(PayloadSizing::Fixed);
    let c = bus.prepare_loan_route(&four, fixed)?;
    let tx = bus.reserve_loan(c, &four)?;
    assert_eq!(bus.commit_loan(tx, Some(3)), Err(bad()));
    let mark = bus.loan_drain_mark();
    assert_eq!(bus.try_receive_loan(c, mark)?, RxPoll::Empty);

    // One code for each cause, in this order when several apply.
    let too_long = frame(Some(33))?;
    let mut held = Vec::new();
    while let Ok(tx) = bus.reserve_loan(a, &four) {
        held.push(tx);
    }
    assert!(held.len() >= SLOTS);
    let unknown = RouteHandle::new(a.origin(), 99, 0);
    assert_eq!(
        bus.reserve_loan(unknown, &too_long),
        refused(UCode::NotFound)
    );
    assert_eq!(
        bus.reserve_loan(a, &too_long),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(
        bus.reserve_loan(a, &four),
        refused(UCode::ResourceExhausted)
    );
    for tx in held {
        ok(bus.abort_loan(tx))?;
    }
    settle(bus)?;

    // A closed route refuses its reservations and drops what was queued.
    ok(publish_copy(bus, a, &four, Some(b"gone")))?;
    let tx = bus.reserve_loan(a, &four)?;
    bus.close_route(a)?;
    let closed = pre_fill(UCode::NotFound.into());
    assert_eq!(bus.commit_loan(tx, Some(4)), Err(closed));
    assert_eq!(bus.admission(a), refused(UCode::NotFound));
    assert_eq!(bus.close_route(a), Ok(()));
    assert_eq!(bus.close_route(unknown), refused(UCode::NotFound));
    settle(bus)?;

    // More frames than slots, on a transport that this code knows nothing about.
    for round in 0..4 * SLOTS {
        let byte = u8::try_from(round)?;
        ok(publish_copy(bus, b, &four, Some(&[byte; 4])))?;
        let rx = loan(bus, b)?;
        assert_eq!(bus.view(&rx)?, Some(&[byte; 4][..]));
        ok(bus.return_loan(rx))?;
        settle(bus)?;
    }
    bus.close_route(b)?;
    bus.close_route(c)?;
    endpoint_contract(bus, format)
}

const ONE: TransportOrigin = TransportOrigin(1);
const TWO: TransportOrigin = TransportOrigin(2);

#[test]
fn an_external_transport_keeps_the_contract() -> Outcome {
    for codec in [PLAIN, MASKED] {
        let (mut bus, mut other) = (Pool::new(ONE, codec), Pool::new(TWO, codec));
        contract(&mut bus, &mut other, codec.format)?;
    }
    Ok(())
}

#[test]
fn the_loopback_keeps_the_same_contract() -> Outcome {
    let mut bus = Loopback::<SLOTS, 32, TOKEN, 128>::new(ONE);
    let mut other = Loopback::<SLOTS, 32, TOKEN, 128>::new(TWO);
    contract(&mut bus, &mut other, WireFormatId(9))
}

/// Polls until a frame arrives, and sleeps only when the queue is empty. Returns
/// the loan and the number of polls that hit the work limit.
fn receive_or_sleep<T: UZeroCopyTransportCore<TOKEN, 128>>(
    bus: &mut T,
    route: RouteHandle,
) -> Result<Option<(RxLease, u32)>, UStatusCode> {
    let (mark, mut retries) = (bus.loan_drain_mark(), 0);
    loop {
        match bus.try_receive_loan(route, mark)? {
            RxPoll::Frame(loan) => return Ok(Some((loan, retries))),
            RxPoll::Empty => return Ok(None),
            RxPoll::WorkLimit => retries += 1,
        }
    }
}

#[test]
fn a_receiver_never_sleeps_while_frames_are_queued() -> Outcome {
    let topic = topic()?;
    for codec in [PLAIN, MASKED] {
        let frame = frame(&topic, Some(4), codec.format)?;
        let mut bus = Pool::new(ONE, codec);
        let route = bus.prepare_loan_route(&frame, both_ways(4)?)?;
        let mut raw = frame.attributes().as_attributes_ref();
        raw.id = Some(UUID::from_words(0x6000, 0x8000_0000_0000_0001));
        let invalid = Frame::for_len(&raw, Some(4), codec.format)?;
        assert_eq!(
            bus.reserve_loan(route, &invalid),
            refused(UCode::InvalidArgument)
        );
        assert!(bus
            .slots
            .iter()
            .all(|s| s.generation == 0 && matches!(s.state, State::Free)));
        raw.token = Some(b"no-silent-loss");
        let mut bytes = [0x55; SLOT_LEN];
        assert_eq!(
            codec.encode(&Header::from_ref(&raw)?, &mut bytes),
            refused(UCode::InvalidArgument)
        );
        assert_eq!(bytes, [0x55; SLOT_LEN]);
        ok(publish_copy(&mut bus, route, &frame, Some(b"bad1")))?;
        bus.corrupt_queued();
        ok(publish_copy(&mut bus, route, &frame, Some(b"bad2")))?;
        let (_, i, _) = *bus.queue.back().ok_or("missing second frame")?;
        let s = bus.slots.get_mut(i).ok_or("missing slot")?;
        *s.bytes.get_mut(7).ok_or("missing version")? ^= 0x10;
        let decoded = codec.decode(s.bytes.get(..s.metadata_len).ok_or("bad length")?)?;
        assert_eq!(decoded.id().map(|id| id.version()), Some(6));
        assert_eq!(
            decoded.validate(true),
            Err(up_core::UAttributesValidationError::InvalidId)
        );
        ok(publish_copy(&mut bus, route, &frame, Some(b"good")))?;
        let (rx, retries) = receive_or_sleep(&mut bus, route)?.ok_or("slept on a queued frame")?;
        assert_eq!((bus.view(&rx)?, retries), (Some(&b"good"[..]), 1));
        assert_eq!(bus.loans(), 1);
        ok(bus.return_loan(rx))?;
        assert!(receive_or_sleep(&mut bus, route)?.is_none());
    }
    Ok(())
}

#[test]
fn a_failed_commit_says_whether_a_resend_is_safe() -> Outcome {
    let topic = topic()?;
    let frame = frame(&topic, Some(4), PLAIN.format)?;
    let mut bus = Pool::new(ONE, PLAIN);
    let route = bus.prepare_loan_route(&frame, both_ways(4)?)?;
    let mark = bus.loan_drain_mark();

    bus.link = Link::Down;
    let refusal = publish_copy(&mut bus, route, &frame, Some(b"data")).err();
    let refusal = refusal.ok_or("the link is down")?;
    assert_eq!(refusal.exposure(), Exposure::NotExposed);
    assert_eq!(bus.try_receive_loan(route, mark)?, RxPoll::Empty);

    bus.link = Link::AckLost;
    let refusal = publish_copy(&mut bus, route, &frame, Some(b"data")).err();
    let refusal = refusal.ok_or("the acknowledgement is lost")?;
    assert_eq!(refusal.exposure(), Exposure::Uncertain);
    assert_eq!(refusal.status(), UCode::Unknown.into());
    assert!(refusal.into_reservation().is_none());
    let rx = loan(&mut bus, route)?;
    assert_eq!(bus.view(&rx)?, Some(&b"data"[..]));
    ok(bus.return_loan(rx))
}

#[test]
fn returned_slots_stay_charged_until_service() -> Outcome {
    let topic = topic()?;
    let frame = frame(&topic, Some(4), PLAIN.format)?;
    let mut bus = Pool::new(ONE, PLAIN);
    let route = bus.prepare_loan_route(&frame, both_ways(4)?)?;
    for _ in 0..SLOTS {
        ok(publish_copy(&mut bus, route, &frame, Some(b"data")))?;
    }
    let (first, second) = (loan(&mut bus, route)?, loan(&mut bus, route)?);
    // An exhausted loan budget is a refusal, not an empty queue.
    let mark = bus.loan_drain_mark();
    assert_eq!(
        bus.try_receive_loan(route, mark),
        refused(UCode::ResourceExhausted)
    );
    ok(bus.return_loan(first))?;
    ok(bus.return_loan(second))?;
    assert_eq!(
        bus.reserve_loan(route, &frame),
        refused(UCode::ResourceExhausted)
    );

    let report = bus.service(1)?;
    assert_eq!((report.completed, report.more_work), (1, true));
    let report = bus.service(8)?;
    assert_eq!((report.completed, report.more_work), (1, false));
    let tx = bus.reserve_loan(route, &frame)?;
    ok(bus.abort_loan(tx))
}

#[test]
fn directions_and_metadata_limits_are_kept() -> Outcome {
    let topic = topic()?;
    let frame = frame(&topic, Some(4), PLAIN.format)?;
    let mut bus = Pool::new(ONE, PLAIN);
    let path = AdmissionPath::SnapshotUntrustedWriter;
    let receive = RouteSetup::new(path, RouteDirection::ReceiveOnly, 8, 4)?;
    let send = RouteSetup::new(path, RouteDirection::SendOnly, 8, 4)?;
    let (rx, tx) = (
        bus.prepare_loan_route(&frame, receive)?,
        bus.prepare_loan_route(&frame, send)?,
    );
    assert_eq!(
        bus.reserve_loan(rx, &frame),
        refused(UCode::FailedPrecondition)
    );
    let mark = bus.loan_drain_mark();
    assert_eq!(
        bus.try_receive_loan(tx, mark),
        refused(UCode::FailedPrecondition)
    );
    let tight = bus.prepare_loan_route(&frame, send.with_max_metadata_len(8))?;
    assert_eq!(
        bus.reserve_loan(tight, &frame),
        refused(UCode::InvalidArgument)
    );
    // Nothing was charged.
    for _ in 0..SLOTS {
        bus.reserve_loan(tx, &frame).map(|_held| ())?;
    }
    Ok(())
}

/// The codec contract that slots rely on: no write on refusal, and a second
/// codec that reads only its own bytes.
#[test]
fn a_metadata_codec_needs_no_new_trait() -> Outcome {
    let topic = topic()?;
    let frame = frame(&topic, Some(4), PLAIN.format)?;
    let mut out = [0xA5; 64];
    let used = encode_checked(&PLAIN, frame.attributes(), &mut out)?;
    let encoded = out.get(..used).ok_or("length")?;
    assert!(PLAIN.decode(encoded)? == *frame.attributes());
    assert!(MASKED.decode(encoded).is_err());
    let mut short = vec![0xA5; used - 1];
    assert!(PLAIN.encode(frame.attributes(), &mut short).is_err());
    assert!(short.iter().all(|byte| *byte == 0xA5));
    assert!(encode_checked(&PLAIN, frame.attributes(), &mut short).is_err());
    assert!(short.iter().all(|byte| *byte == 0));
    Ok(())
}

/// A native type of eight bytes with three bytes of padding after `flag`.
struct Sample {
    speed: u32,
    flag: u8,
}

struct SampleWire;

impl UNativeWire for SampleWire {
    type Native = Sample;

    fn layout_id(&self) -> u32 {
        0x5A
    }

    fn inspect(&self, bytes: &[u8]) -> Result<Sample, UStatusCode> {
        match bytes {
            [a, b, c, d, flag, _, _, _] => Ok(Sample {
                speed: u32::from_le_bytes([*a, *b, *c, *d]),
                flag: *flag,
            }),
            _ => refused(UCode::InvalidArgument),
        }
    }

    fn write_into(&self, value: &Sample, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let out = out.get_mut(..8).ok_or(UCode::OutOfRange)?;
        for (to, from) in out.iter_mut().zip(value.speed.to_le_bytes()) {
            *to = from;
        }
        if let Some(to) = out.get_mut(4) {
            *to = value.flag;
        }
        Ok(8)
    }
}

/// Safe code writes a native value into a loaned slot, and its padding is zero.
fn write_native<T: UZeroCopyTransportCore<TOKEN, 128>>(
    bus: &mut T,
    format: WireFormatId,
) -> Outcome {
    let topic = topic()?;
    let frame = frame(&topic, Some(8), format)?;
    let route = bus.prepare_loan_route(&frame, both_ways(8)?.with_sizing(PayloadSizing::Fixed))?;
    let sample = Sample {
        speed: 0x0102_0304,
        flag: 7,
    };
    // Leave other bytes in the slot first.
    ok(publish_copy(bus, route, &frame, Some(&[0xFF; 8])))?;
    let rx = loan(bus, route)?;
    ok(bus.return_loan(rx))?;
    settle(bus)?;

    let tx = bus.reserve_loan(route, &frame)?;
    let used = write_checked(&SampleWire, &sample, bus.slot_mut(&tx)?)?;
    ok(bus.commit_loan(tx, Some(u32::try_from(used)?)))?;
    let rx = loan(bus, route)?;
    let bytes = bus.view(&rx)?.ok_or("payload")?;
    assert_eq!(bytes, [4, 3, 2, 1, 7, 0, 0, 0]);
    let read = SampleWire.inspect(bytes)?;
    assert_eq!((read.speed, read.flag), (sample.speed, sample.flag));

    let mut short = [0xA5; 7];
    let refusal = SampleWire.write_into(&sample, &mut short);
    assert_eq!((refusal, short), (refused(UCode::OutOfRange), [0xA5; 7]));
    let refusal = write_checked(&SampleWire, &sample, &mut short);
    assert_eq!((refusal, short), (refused(UCode::OutOfRange), [0; 7]));
    ok(bus.return_loan(rx))
}

#[test]
fn native_values_are_written_without_unsafe_code() -> Outcome {
    write_native(&mut Pool::new(ONE, PLAIN), PLAIN.format)?;
    write_native(
        &mut Loopback::<SLOTS, 8, TOKEN, 128>::new(ONE),
        WireFormatId(0),
    )
}

#[test]
fn fixed_mark_excludes_replenishment_and_slots_keep_alignment() -> Outcome {
    let topic = topic()?;
    let frame = frame(&topic, Some(4), PLAIN.format)?;
    let mut bus = Pool::new(ONE, PLAIN);
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        64,
        4,
    )?;
    let route = bus.prepare_loan_route(&frame, setup)?;
    for _ in 0..SLOTS {
        ok(publish_copy(&mut bus, route, &frame, Some(b"old!")))?;
    }
    let mark = bus.loan_drain_mark();
    for _ in 0..SLOTS {
        let RxPoll::Frame(rx) = bus.try_receive_loan(route, mark)? else {
            return Err("old frame missing".into());
        };
        let data = bus.view(&rx)?.ok_or("missing payload")?;
        assert_eq!(data.as_ptr().align_offset(64), 0);
        assert_eq!(data, b"old!");
        ok(bus.return_loan(rx))?;
        settle(&mut bus)?;
        ok(publish_copy(&mut bus, route, &frame, Some(b"new!")))?;
    }
    assert_eq!(bus.try_receive_loan(route, mark)?, RxPoll::Empty);
    let next = bus.loan_drain_mark();
    for _ in 0..SLOTS {
        let RxPoll::Frame(rx) = bus.try_receive_loan(route, next)? else {
            return Err("new frame missing".into());
        };
        assert_eq!(bus.view(&rx)?, Some(&b"new!"[..]));
        ok(bus.return_loan(rx))?;
        settle(&mut bus)?;
    }
    assert_eq!(bus.try_receive_loan(route, next)?, RxPoll::Empty);
    Ok(())
}

#[test]
fn malformed_success_on_error_preserves_the_loan_and_outputs() -> Outcome {
    use up_core::{deliver_loan, DeliveryError};
    let topic = topic()?;
    let f = frame(&topic, Some(4), PLAIN.format)?;
    let mut out = frame(&topic, None, PLAIN.format)?;
    let mut buf = [0xaa; 4];
    let mut bus = Pool::new(ONE, PLAIN);
    let route = bus.prepare_loan_route(&f, both_ways(4)?)?;
    ok(publish_copy(&mut bus, route, &f, Some(b"data")))?;
    let mark = bus.loan_drain_mark();
    bus.link = Link::BadPoll;
    assert_eq!(
        deliver_copy(&mut bus, route, mark, &mut out, &mut buf),
        Err(DeliveryError::Poll(UCode::Internal.into()))
    );
    bus.link = Link::BadView;
    let Err(DeliveryError::Retained(e, rx)) =
        deliver_copy(&mut bus, route, mark, &mut out, &mut buf)
    else {
        return Err("lost loan".into());
    };
    assert_eq!(e, UCode::Internal.into());
    bus.link = Link::BadMetadata;
    let Err(DeliveryError::Retained(e, rx)) = deliver_loan(&mut bus, rx, &mut out, &mut buf) else {
        return Err("lost retry".into());
    };
    assert_eq!(e, UCode::Internal.into());
    assert_eq!(out.payload_len(), None);
    assert_eq!(buf, [0xaa; 4]);
    bus.link = Link::Up;
    assert_eq!(
        ok(deliver_loan(&mut bus, rx, &mut out, &mut buf))?,
        RxCopy::Frame {
            payload_len: Some(4)
        }
    );
    assert_eq!(&buf, b"data");
    assert_eq!(bus.loans(), 0);
    Ok(())
}
