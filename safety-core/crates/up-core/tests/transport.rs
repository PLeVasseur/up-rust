// SPDX-License-Identifier: Apache-2.0
//! Frame metadata, the lease table, the loopback's three cores and the wire
//! helpers. Every refusal is reached, and its effect on custody is checked.
//! `external_transport.rs` covers the rules that every zero-copy transport
//! shares.
#![allow(clippy::arithmetic_side_effects)]

use core::error::Error;
use up_core::frame::{AdmissionPath, DrainMark, PayloadSizing, TransportOrigin};
use up_core::lease::{LeaseState, LeaseTable, RxLease, TxReservation};
use up_core::loopback::{Loopback, LOOPBACK_ALIGN};
use up_core::platform::PowerOfTwoAlign;
use up_core::profiles::{StandardBus, StandardFrame};
use up_core::transport::{
    deliver_copy, deliver_loan, publish_copy, write_at, CommitRefused, DeliveryError, Exposure,
    HandoffRefused, ReturnRefused, RxCopy, RxPoll, ServiceReport, SettledCommitError,
    UOwnedTransportCore,
};
use up_core::wire::{
    check_view_layout, check_wire_format, decode_into_checked, decode_view_checked, encode_checked,
    inspect_checked, inspect_view_checked, layout_admits, open_native_view, wire_outer_extent,
    write_checked, NoEnvelope, UNativeWire, UNativeWireView, USerializedWireCore,
    USerializedWireLen, USerializedWireOwned, USerializedWireView, UpNativeLayout, VerifiedSpan,
    VerifiedView, WireEnvelope, WireEnvelopeVerify,
};
use up_core::{
    EncodingId, FrameMeta, RouteDirection, RouteHandle, RouteSetup, UAttributes, UAttributesRef,
    UCode, UMessageType, UStatusCode, UTransportCore, UZeroCopyTransportCore, WireFormatId,
};

type Outcome = Result<(), Box<dyn Error>>;
type Frame = FrameMeta<16, 128>;
type Bus = Loopback<4, 32, 16, 128>;

fn ok<T, E: core::fmt::Display>(result: Result<T, E>) -> Result<T, Box<dyn Error>> {
    result.map_err(|error| error.to_string().into())
}

const ONE: TransportOrigin = TransportOrigin(1);
const ALL: DrainMark = DrainMark(u64::MAX);

fn refused<T>(code: UCode) -> Result<T, UStatusCode> {
    Err(code.into())
}

static TOPIC: up_core::UUri = up_core::UUri::from_packed_fields(
    up_core::AuthorityName::empty(),
    up_core::EntityId::from_parts(0x10AB, 1),
    1,
    0x8001,
);
const GOOD: up_core::UUID = up_core::UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
fn header(payload: bool) -> UAttributesRef<'static> {
    let view = UAttributesRef {
        kind: Some(UMessageType::Publish),
        id: Some(GOOD),
        source: Some(&TOPIC),
        encoding: payload.then_some(EncodingId(1)),
        ..UAttributesRef::empty()
    };
    assert_eq!(view.validate(payload), Ok(()));
    view
}

fn frame(len: Option<usize>, format: u16) -> Result<Frame, UStatusCode> {
    FrameMeta::for_len(&header(len.is_some()), len, WireFormatId(format))
}

fn setup(direction: RouteDirection, max: u32) -> Result<RouteSetup, UStatusCode> {
    RouteSetup::new(AdmissionPath::DirectTrustedSealed, direction, 8, max)
}

fn bus() -> Result<(Bus, RouteHandle), UStatusCode> {
    let mut bus = Bus::new(ONE);
    let setup = setup(RouteDirection::Bidirectional, 32)?;
    let route = UZeroCopyTransportCore::prepare_loan_route(&mut bus, &frame(None, 2)?, setup)?;
    Ok((bus, route))
}

#[test]
fn a_frame_keeps_its_length_and_presence() -> Outcome {
    let four = frame(Some(4), 9)?;
    assert_eq!(
        (four.payload_len(), four.wire_format()),
        (Some(4), WireFormatId(9))
    );
    assert!(four.attributes().as_attributes_ref() == header(true));
    assert!(four.describes(Some(b"wxyz")) && !four.describes(Some(b"abc")));
    assert!(!four.describes(None));
    assert!(FrameMeta::describe(&header(true), Some(b"abcd"), WireFormatId(9))? == four);
    let moved = UAttributes::from_ref(&header(true))?;
    assert!(FrameMeta::from_attributes(moved, Some(4), WireFormatId(9))? == four);

    let (empty, absent) = (frame(Some(0), 9)?, frame(None, 9)?);
    assert!(empty.describes(Some(b"")) && !empty.describes(None));
    assert!(absent.describes(None) && !absent.describes(Some(b"")));
    assert!(empty != absent && four != frame(Some(4), 8)? && four != frame(Some(5), 9)?);

    // The encoding tracks the payload, for every constructor.
    for (encoded, len) in [(true, None), (false, Some(0))] {
        let view = header(encoded);
        let format = WireFormatId(9);
        assert_eq!(
            Frame::for_len(&view, len, format).err(),
            Some(UCode::InvalidArgument.into())
        );
        let owned = UAttributes::from_ref(&view)?;
        assert_eq!(
            Frame::check_attributes_len(&owned, len),
            refused(UCode::InvalidArgument)
        );
        assert_eq!(owned.as_attributes_ref(), view);
        Frame::check_attributes_len(&owned, encoded.then_some(0))?;
        let refusal = Frame::from_attributes(owned, len, format).err();
        assert_eq!(refusal, Some(UCode::InvalidArgument.into()));
    }
    // Text that does not fit is refused.
    let long = UAttributesRef {
        token: Some(&[b't'; 17]),
        ..header(false)
    };
    let refusal = Frame::for_len(&long, None, WireFormatId(0)).err();
    assert_eq!(refusal, Some(UCode::ResourceExhausted.into()));
    assert!(FrameMeta::<17, 128>::for_len(&long, None, WireFormatId(0)).is_ok());
    #[cfg(target_pointer_width = "64")]
    assert_eq!(
        Frame::for_len(&header(true), Some(1 << 32), WireFormatId(0)).err(),
        Some(UCode::OutOfRange.into())
    );
    Ok(())
}

#[test]
fn from_attributes_refuses_credentialed_payload_mismatch() -> Outcome {
    let secret = b"SECRET_TOKEN_42!";
    for (encoded, len) in [(true, None), (false, Some(10))] {
        let view = UAttributesRef {
            token: Some(secret),
            ..header(encoded)
        };
        let owned = UAttributes::from_ref(&view)?;
        assert_eq!(
            Frame::from_attributes(owned, len, WireFormatId(1)).err(),
            Some(UCode::InvalidArgument.into())
        );
    }
    #[cfg(target_pointer_width = "64")]
    {
        let view = UAttributesRef {
            token: Some(secret),
            ..header(true)
        };
        let owned = UAttributes::from_ref(&view)?;
        assert_eq!(
            Frame::from_attributes(owned, Some(1 << 32), WireFormatId(1)).err(),
            Some(UCode::OutOfRange.into())
        );
    }
    let valid_view = UAttributesRef {
        token: Some(secret),
        ..header(true)
    };
    let valid = Frame::from_attributes(
        UAttributes::from_ref(&valid_view)?,
        Some(4),
        WireFormatId(1),
    )?;
    assert_eq!(valid.attributes().token(), Some(secret.as_slice()));
    Ok(())
}

#[test]
fn a_written_length_is_checked_against_the_reservation() -> Outcome {
    use PayloadSizing::{Bounded, Fixed};
    let lengths = [None, Some(0), Some(3), Some(4), Some(5)];
    for sizing in [Bounded, Fixed] {
        for reserved in lengths {
            for written in lengths {
                let expected = match (reserved, written) {
                    (None, None) => true,
                    (Some(most), Some(len)) => len == most || (sizing == Bounded && len < most),
                    _ => false,
                };
                assert_eq!(sizing.admits(reserved, written), expected);
                let mut meta = frame(reserved.map(|len| len as usize), 1)?;
                let before = frame(reserved.map(|len| len as usize), 1)?;
                if expected {
                    meta.record_written(sizing, written)?;
                    assert_eq!(meta.payload_len(), written);
                    assert!(meta.attributes() == before.attributes());
                } else {
                    let refusal = meta.record_written(sizing, written);
                    assert_eq!(refusal, refused(UCode::InvalidArgument));
                    assert!(meta == before);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn a_route_setup_keeps_every_field() -> Outcome {
    let path = AdmissionPath::SnapshotUntrustedWriter;
    let limit = if cfg!(miri) { 70 } else { 9000 };
    let more = [2048, 4096, 4097, 8192, 1 << 31, u32::MAX];
    for align in (0..=limit).chain(more) {
        let made = RouteSetup::new(path, RouteDirection::SendOnly, align, 10);
        assert_eq!(
            made.is_ok(),
            align.is_power_of_two() && align <= 4096,
            "{align}"
        );
        assert!(made.is_ok() || made == refused(UCode::InvalidArgument));
    }
    let plain = RouteSetup::new(path, RouteDirection::ReceiveOnly, 64, 1500)?;
    assert_eq!(
        (plain.path(), plain.align(), plain.max_payload_len()),
        (path, 64, 1500)
    );
    assert_eq!(
        (plain.sizing(), plain.max_metadata_len()),
        (PayloadSizing::Bounded, None)
    );
    let full = plain
        .with_sizing(PayloadSizing::Fixed)
        .with_max_metadata_len(99);
    assert_eq!(
        (full.sizing(), full.max_metadata_len()),
        (PayloadSizing::Fixed, Some(99))
    );
    assert_eq!(
        (full.path(), full.align(), full.max_payload_len()),
        (path, 64, 1500)
    );
    assert_eq!(
        (plain.direction(), full.direction()),
        (RouteDirection::ReceiveOnly, plain.direction())
    );
    for (direction, send, receive) in [
        (RouteDirection::SendOnly, true, false),
        (RouteDirection::ReceiveOnly, false, true),
        (RouteDirection::Bidirectional, true, true),
    ] {
        assert_eq!(
            (direction.allows_send(), direction.allows_receive()),
            (send, receive)
        );
    }
    Ok(())
}

#[test]
fn a_lease_table_follows_each_slot() -> Outcome {
    let (r1, r2) = (RouteHandle::new(ONE, 1, 0), RouteHandle::new(ONE, 2, 0));
    let mut table = LeaseTable::<3>::new(ONE);
    assert_eq!(
        (table.free_slots(), table.drain_mark(), table.origin()),
        (3, DrainMark(0), ONE)
    );
    assert_eq!(
        (table.state(2), table.state(3)),
        (Some(LeaseState::Free), None)
    );
    let a = table.reserve(r1, 8)?;
    assert_eq!(
        (a.origin(), a.slot(), a.generation(), a.capacity()),
        (ONE, 0, 0, 8)
    );
    assert_eq!(table.reserved(&a), Ok((r1, 8)));
    assert_eq!(table.state(0), Some(LeaseState::Reserved));
    let (b, c) = (table.reserve(r1, 4)?, table.reserve(r2, 4)?);
    assert_eq!(table.reserve(r1, 1), refused(UCode::ResourceExhausted));

    // Receivers see commit order and only their own route.
    ok(table.commit(b, 4))?;
    ok(table.commit(a, 8))?;
    ok(table.commit(c, 1))?;
    let other_route = RouteHandle::new(ONE, 1, 1);
    assert_eq!(table.take_ready(other_route, ALL), None);
    let first = table.take_ready(r1, ALL).ok_or("frame")?;
    assert_eq!((first.slot(), table.ready_len(&first)), (1, Ok(4)));
    let second = table.take_ready(r1, ALL).ok_or("frame")?;
    assert_eq!(
        (second.origin(), second.slot(), second.generation()),
        (ONE, 0, 0)
    );
    assert_eq!(table.take_ready(r1, ALL), None);
    assert_eq!(table.state(1), Some(LeaseState::Loaned));
    ok(table.release(first))?;
    ok(table.release(second))?;
    // Free slots come back at the next generation.
    for generation in [1, 2] {
        let again = table.reserve(r2, 0)?;
        assert_eq!((again.slot(), again.generation()), (0, generation));
        ok(table.abort(again))?;
    }
    // A frame can be dropped from the queue, but not from under a holder.
    assert!(!table.discard(2, r1) && !table.discard(0, r2) && !table.discard(9, r2));
    assert!(table.discard(2, r2) && !table.discard(2, r2));
    assert_eq!(table.free_slots(), 3);
    assert_eq!(
        LeaseTable::<0>::new(ONE).reserve(r1, 0),
        refused(UCode::ResourceExhausted)
    );
    Ok(())
}

#[test]
fn foreign_and_stale_tokens_change_nothing() -> Outcome {
    let route = RouteHandle::new(ONE, 0, 0);
    let mut table = LeaseTable::<2>::new(ONE);
    let mut other = LeaseTable::<2>::new(TransportOrigin(2));
    // Both tables are fresh, so slot and generation are the same.
    let (mine, theirs) = (table.reserve(route, 4)?, other.reserve(route, 4)?);
    assert_eq!(
        (mine.slot(), mine.generation()),
        (theirs.slot(), theirs.generation())
    );
    assert_eq!(table.reserved(&theirs), refused(UCode::FailedPrecondition));
    let refusal = table.commit(theirs, 1).err().ok_or("foreign commit")?;
    assert_eq!(refusal.status(), UCode::FailedPrecondition.into());
    ok(other.abort(refusal.into_reservation().ok_or("lost writer")?))?;
    assert_eq!(other.free_slots(), 2);
    assert_eq!(table.reserved(&mine), Ok((route, 4)));
    ok(table.commit(mine, 2))?;
    let mark = table.drain_mark();

    for (origin, slot, generation) in [
        (TransportOrigin(2), 0, 0),
        (ONE, 1, 0),
        (ONE, 0, 1),
        (ONE, 9, 0),
    ] {
        let forged = || RxLease::issue(origin, slot, generation);
        assert_eq!(
            table.ready_len(&forged()),
            refused(UCode::FailedPrecondition)
        );
        assert_eq!(
            table.unloan(forged()).map_err(|e| e.status()),
            refused(UCode::FailedPrecondition)
        );
        assert_eq!(
            table.release(forged()).map_err(|e| e.status()),
            refused(UCode::FailedPrecondition)
        );
        let forged = TxReservation::issue(origin, slot, generation, 4);
        assert_eq!(
            table.abort(forged).map_err(|e| e.status()),
            refused(UCode::FailedPrecondition)
        );
    }
    assert_eq!(
        (table.state(0), table.drain_mark()),
        (Some(LeaseState::Ready), mark)
    );

    // A token that was used once is stale, even when it is issued again.
    let rx = table.take_ready(route, mark).ok_or("frame")?;
    let copy = RxLease::issue(rx.origin(), rx.slot(), rx.generation());
    ok(table.release(rx))?;
    assert_eq!(
        table.release(copy).map_err(|e| e.status()),
        refused(UCode::FailedPrecondition)
    );
    Ok(())
}

#[test]
fn refused_commits_and_unloans_keep_the_order() -> Outcome {
    let route = RouteHandle::new(ONE, 5, 0);
    let mut table = LeaseTable::<4>::new(ONE);
    let long = table.reserve(route, 4)?;
    assert_eq!(
        table.commit(long, 5).map_err(|e| e.status()),
        refused(UCode::InvalidArgument)
    );
    assert_eq!((table.free_slots(), table.drain_mark()), (4, DrainMark(0)));
    for len in [1, 2] {
        let tx = table.reserve(route, 8)?;
        ok(table.commit(tx, len))?;
    }
    let mark = table.drain_mark();
    let late = table.reserve(route, 8)?;
    ok(table.commit(late, 3))?;

    let head = table.take_ready(route, mark).ok_or("frame")?;
    ok(table.unloan(head))?;
    let mut seen = Vec::new();
    while let Some(rx) = table.take_ready(route, mark) {
        seen.push(table.ready_len(&rx)?);
        ok(table.release(rx))?;
    }
    assert_eq!(seen, [1, 2]); // the late frame waits for the next drain
    let rest = table.take_ready(route, table.drain_mark()).ok_or("frame")?;
    assert_eq!(table.ready_len(&rest), Ok(3));
    Ok(())
}

#[test]
fn loopback_routes_are_admitted_once_and_reused_after_closing() -> Outcome {
    let mut bus = Loopback::<2, 32, 16, 128>::new(ONE);
    let none = frame(None, 1)?;
    let (path, both) = (
        AdmissionPath::SnapshotUntrustedWriter,
        RouteDirection::Bidirectional,
    );
    let wide = RouteSetup::new(path, both, 2 * LOOPBACK_ALIGN, 16)?;
    let refusal = UZeroCopyTransportCore::prepare_loan_route(&mut bus, &none, wide);
    assert_eq!(refusal, refused(UCode::FailedPrecondition));
    let refusal = UTransportCore::prepare_classic_route(&mut bus, &none, setup(both, 33)?);
    assert_eq!(refusal, refused(UCode::ResourceExhausted));

    let small = RouteSetup::new(path, both, 1, 32)?;
    let r0 = UOwnedTransportCore::prepare_owned_route(&mut bus, &none, small)?;
    let r1 = UTransportCore::prepare_classic_route(&mut bus, &none, small)?;
    assert_eq!(
        (r0.origin(), r0.index(), r1.index(), r1.generation()),
        (ONE, 0, 1, 0)
    );
    let refusal = UZeroCopyTransportCore::prepare_loan_route(&mut bus, &none, small);
    assert_eq!(refusal, refused(UCode::ResourceExhausted));
    assert_eq!(bus.admission(r1), Ok(path));

    // A new route at the same index is not the old one.
    let held = UZeroCopyTransportCore::reserve_loan(&mut bus, r0, &none)?;
    bus.close_route(r0)?;
    let again = UZeroCopyTransportCore::prepare_loan_route(&mut bus, &none, small)?;
    assert_eq!((again.index(), again.generation()), (0, 1));
    assert_eq!(bus.admission(r0), refused(UCode::NotFound));
    let refusal = UZeroCopyTransportCore::commit_loan(&mut bus, held, None);
    assert_eq!(
        refusal,
        Err(
            CommitRefused::new(UCode::NotFound.into(), Exposure::NotExposed)
                .ok_or("zero refusal")?
        )
    );
    assert_eq!(bus.close_route(r0), Ok(()));
    assert_eq!(bus.admission(again), Ok(path));

    for unknown in [
        RouteHandle::new(ONE, 2, 0),
        RouteHandle::new(ONE, 0, 2),
        RouteHandle::new(TransportOrigin(2), 1, 0),
    ] {
        assert_eq!(bus.close_route(unknown), refused(UCode::NotFound));
        assert_eq!(bus.admission(unknown), refused(UCode::NotFound));
        let refusal = UZeroCopyTransportCore::try_receive_loan(&mut bus, unknown, ALL);
        assert_eq!(refusal, refused(UCode::NotFound));
    }
    assert_eq!(bus.free_slots(), 2);
    Ok(())
}

#[test]
fn loopback_directions_and_formats_charge_nothing() -> Outcome {
    let mut bus = Bus::new(ONE);
    let four = frame(Some(4), 2)?;
    let receive = setup(RouteDirection::ReceiveOnly, 32)?;
    let rx = UZeroCopyTransportCore::prepare_loan_route(&mut bus, &four, receive)?;
    let send = setup(RouteDirection::SendOnly, 32)?;
    let tx = UZeroCopyTransportCore::prepare_loan_route(&mut bus, &four, send)?;
    let wrong_way = UCode::FailedPrecondition;
    assert_eq!(
        UZeroCopyTransportCore::reserve_loan(&mut bus, rx, &four),
        refused(wrong_way)
    );
    assert_eq!(
        UOwnedTransportCore::reserve_owned(&mut bus, rx, Some(4)),
        refused(wrong_way)
    );
    assert_eq!(
        UZeroCopyTransportCore::try_receive_loan(&mut bus, tx, ALL),
        refused(wrong_way)
    );
    let other_format = UZeroCopyTransportCore::reserve_loan(&mut bus, tx, &frame(Some(4), 3)?);
    assert_eq!(other_format, refused(UCode::InvalidArgument));
    assert_eq!(bus.free_slots(), 4);
    let idle = ServiceReport {
        completed: 0,
        faulted: 0,
        more_work: false,
    };
    assert_eq!(bus.service(8), Ok(idle));
    Ok(())
}

#[test]
fn loopback_slots_are_aligned_and_loans_outlive_a_closed_route() -> Outcome {
    let (mut bus, route) = bus()?;
    for _ in 0..2 {
        let tx = UZeroCopyTransportCore::reserve_loan(&mut bus, route, &frame(Some(3), 2)?)?;
        let slot = bus.slot_mut(&tx)?;
        assert_eq!(slot.len(), 3);
        assert_eq!(slot.as_ptr().addr() % LOOPBACK_ALIGN as usize, 0);
        slot.copy_from_slice(b"abc");
        ok(UZeroCopyTransportCore::commit_loan(&mut bus, tx, Some(3)))?;
    }
    let RxPoll::Frame(rx) = UZeroCopyTransportCore::try_receive_loan(&mut bus, route, ALL)? else {
        return Err("no frame".into());
    };
    bus.close_route(route)?;
    assert_eq!(bus.free_slots(), 3); // the queued frame is gone, the loan is not
    assert_eq!(bus.view(&rx), Ok(Some(&b"abc"[..])));
    ok(bus.return_loan(rx))?;
    assert_eq!(bus.free_slots(), 4);
    Ok(())
}

#[test]
fn classic_receive_keeps_a_frame_that_does_not_fit() -> Outcome {
    let (mut bus, route) = bus()?;
    let five = frame(Some(5), 2)?;
    UTransportCore::send(&mut bus, route, &five, Some(b"hello"))?;
    let invalid = Err(
        SettledCommitError::new(UCode::InvalidArgument.into(), Exposure::NotExposed)
            .ok_or("zero refusal")?,
    );
    assert_eq!(
        UTransportCore::send(&mut bus, route, &five, Some(b"hell")),
        invalid
    );
    assert_eq!(UTransportCore::send(&mut bus, route, &five, None), invalid);
    let mark = UTransportCore::classic_drain_mark(&bus);
    UTransportCore::send(&mut bus, route, &frame(None, 2)?, None)?;

    let mut meta = frame(None, 0)?;
    let mut small = [0xEE; 4];
    let refusal = UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut small);
    assert_eq!(refusal, refused(UCode::ResourceExhausted));
    assert!(small == [0xEE; 4] && meta == frame(None, 0)?);
    let mut out = [0xEE; 8];
    let copied = UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut out)?;
    assert_eq!(
        copied,
        RxCopy::Frame {
            payload_len: Some(5)
        }
    );
    assert_eq!(&out, b"hello\x00\x00\x00");
    assert!(meta == five);
    let copied = UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut out)?;
    assert_eq!(copied, RxCopy::Empty); // the second frame came after the mark
    let copied = UTransportCore::try_receive_classic(&mut bus, route, ALL, &mut meta, &mut [])?;
    assert_eq!(copied, RxCopy::Frame { payload_len: None });
    assert_eq!(bus.free_slots(), 4);
    Ok(())
}

#[test]
fn a_refused_handoff_returns_the_reservation() -> Outcome {
    let (mut bus, route) = bus()?;
    let five = frame(Some(5), 2)?;
    let mut tx = UOwnedTransportCore::reserve_owned(&mut bus, route, Some(5))?;
    let attempts = [
        (frame(Some(6), 2)?, &b"sixsix"[..]), // longer than the reservation
        (frame(Some(5), 2)?, &b"four"[..]),   // not the described length
        (frame(Some(5), 3)?, &b"hello"[..]),  // another wire format
    ];
    for (meta, payload) in attempts {
        let refusal = UOwnedTransportCore::handoff(&mut bus, tx, &meta, Some(payload));
        let refusal = refusal.err().ok_or("accepted")?;
        assert_eq!(refusal.status(), UCode::InvalidArgument.into());
        assert_eq!(refusal.exposure(), Exposure::NotExposed);
        tx = refusal.into_reservation().ok_or("lost the reservation")?;
    }
    ok(UOwnedTransportCore::handoff(
        &mut bus,
        tx,
        &five,
        Some(b"hello"),
    ))?;
    let (mut meta, mut out) = (frame(None, 0)?, [0; 8]);
    let mark = UOwnedTransportCore::owned_drain_mark(&bus);
    let copied =
        UOwnedTransportCore::try_receive_owned(&mut bus, route, mark, &mut meta, &mut out)?;
    assert_eq!(
        copied,
        RxCopy::Frame {
            payload_len: Some(5)
        }
    );
    assert_eq!(out.get(..5), Some(&b"hello"[..]));

    // A foreign reservation comes back too, and a closed route is named.
    let foreign = TxReservation::issue(TransportOrigin(2), 0, 0, 5);
    let refusal = UOwnedTransportCore::handoff(&mut bus, foreign, &five, Some(b"hello"));
    let expected = HandoffRefused::new(
        UCode::FailedPrecondition.into(),
        Exposure::NotExposed,
        Some(TxReservation::issue(TransportOrigin(2), 0, 0, 5)),
    )
    .map_err(|_| "foreign ticket")?;
    assert_eq!(refusal, Err(expected));
    let tx = UOwnedTransportCore::reserve_owned(&mut bus, route, Some(5))?;
    bus.close_route(route)?;
    let refusal = UOwnedTransportCore::handoff(&mut bus, tx, &five, Some(b"hello"));
    let refusal = refusal.err().ok_or("accepted")?;
    assert_eq!(refusal.status(), UCode::NotFound.into());
    ok(UOwnedTransportCore::abort_owned(
        &mut bus,
        refusal.into_reservation().ok_or("lost")?,
    ))?;
    assert_eq!(bus.free_slots(), 4);

    // The zero-copy commit needs the metadata that only its own reserve stores.
    let (mut bus, route) = self::bus()?;
    let tx = UOwnedTransportCore::reserve_owned(&mut bus, route, Some(5))?;
    let refusal = UZeroCopyTransportCore::commit_loan(&mut bus, tx, Some(5));
    assert_eq!(
        refusal,
        Err(
            CommitRefused::new(UCode::InvalidArgument.into(), Exposure::NotExposed)
                .ok_or("zero refusal")?
        )
    );
    assert_eq!(bus.free_slots(), 4);
    Ok(())
}

/// A loopback whose slots cannot be borrowed, to reach the failed-write path.
// Count every effect on the generic publication path. Mode 0 fails a write,
// 1 gives a mismatched view and 2 reports a late return failure.
struct Flaky(Bus, [usize; 4], u8);

impl UZeroCopyTransportCore<16, 128> for Flaky {
    fn prepare_loan_route(
        &mut self,
        meta: &Frame,
        setup: RouteSetup,
    ) -> Result<RouteHandle, UStatusCode> {
        UZeroCopyTransportCore::prepare_loan_route(&mut self.0, meta, setup)
    }
    fn close_route(&mut self, route: RouteHandle) -> Result<(), UStatusCode> {
        self.0.close_route(route)
    }
    fn admission(&self, route: RouteHandle) -> Result<AdmissionPath, UStatusCode> {
        self.0.admission(route)
    }
    fn reserve_loan(
        &mut self,
        route: RouteHandle,
        meta: &Frame,
    ) -> Result<TxReservation, UStatusCode> {
        self.1[0] += 1;
        UZeroCopyTransportCore::reserve_loan(&mut self.0, route, meta)
    }
    fn slot_mut(&mut self, _: &TxReservation) -> Result<&mut [u8], UStatusCode> {
        self.1[1] += 1;
        refused(if self.2 == 3 {
            UCode::Ok
        } else {
            UCode::DataLoss
        })
    }
    fn commit_loan(
        &mut self,
        tx: TxReservation,
        written: Option<u32>,
    ) -> Result<(), CommitRefused> {
        self.1[3] += 1;
        UZeroCopyTransportCore::commit_loan(&mut self.0, tx, written)
    }
    fn abort_loan(&mut self, tx: TxReservation) -> Result<(), CommitRefused> {
        self.1[2] += 1;
        UZeroCopyTransportCore::abort_loan(&mut self.0, tx)
    }
    fn loan_drain_mark(&self) -> DrainMark {
        UZeroCopyTransportCore::loan_drain_mark(&self.0)
    }
    fn try_receive_loan(
        &mut self,
        route: RouteHandle,
        mark: DrainMark,
    ) -> Result<RxPoll, UStatusCode> {
        if self.2 == 0 {
            Ok(RxPoll::WorkLimit)
        } else {
            UZeroCopyTransportCore::try_receive_loan(&mut self.0, route, mark)
        }
    }
    fn view(&self, rx: &RxLease) -> Result<Option<&[u8]>, UStatusCode> {
        if self.2 == 1 {
            Ok(None)
        } else {
            self.0.view(rx)
        }
    }
    fn lease_meta(&self, rx: &RxLease) -> Result<&Frame, UStatusCode> {
        self.0.lease_meta(rx)
    }
    fn return_loan(&mut self, rx: RxLease) -> Result<(), ReturnRefused> {
        self.0.return_loan(rx)?;
        if self.2 == 2 {
            Err(ReturnRefused::consumed(UCode::DataLoss.into()))
        } else {
            Ok(())
        }
    }
    fn service(&mut self, work_limit: u32) -> Result<ServiceReport, UStatusCode> {
        self.0.service(work_limit)
    }
}

#[test]
fn copy_helpers_abort_a_failed_write_and_retry_the_same_loan() -> Outcome {
    let (bus, route) = bus()?;
    let mut flaky = Flaky(bus, [0; 4], 0);
    let one = frame(Some(1), 2)?;
    let refusal = publish_copy(&mut flaky, route, &one, Some(b"x"));
    assert_eq!(
        refusal,
        Err(
            CommitRefused::new(UCode::DataLoss.into(), Exposure::NotExposed)
                .ok_or("zero refusal")?
        )
    );
    assert_eq!(flaky.0.free_slots(), 4);
    assert_eq!(flaky.1, [1, 1, 1, 0]);
    let (mut meta, mut out) = (frame(Some(1), 2)?, [0xEE; 2]);
    let copied = deliver_copy(&mut flaky, route, ALL, &mut meta, &mut out);
    assert_eq!(copied, Ok(RxCopy::WorkLimit));

    let mut bus = flaky.0;
    let three = frame(Some(3), 2)?;
    ok(publish_copy(&mut bus, route, &three, Some(b"abc")))?;
    ok(publish_copy(&mut bus, route, &one, Some(b"z")))?;
    let mark = bus.loan_drain_mark();
    let mut result = deliver_copy(&mut bus, route, mark, &mut meta, &mut out);
    for _ in 0..2 {
        let Err(DeliveryError::Retained(status, loan)) = result else {
            return Err("lost the loan".into());
        };
        assert_eq!(status, UCode::ResourceExhausted.into());
        assert!(out == [0xEE; 2] && meta == one);
        assert_eq!(bus.view(&loan)?, Some(&b"abc"[..]));
        assert_eq!(bus.lease_meta(&loan)?, &three);
        assert_eq!(bus.free_slots(), 2);
        result = deliver_loan(&mut bus, loan, &mut meta, &mut out);
    }
    let Err(DeliveryError::Retained(_, loan)) = result else {
        return Err("lost the retry".into());
    };
    let mut room = [0xEE; 4];
    assert_eq!(
        ok(deliver_loan(&mut bus, loan, &mut meta, &mut room))?,
        RxCopy::Frame {
            payload_len: Some(3)
        }
    );
    assert!(meta == three && room == *b"abc\x00");
    assert_eq!(
        ok(deliver_copy(&mut bus, route, mark, &mut meta, &mut out))?,
        RxCopy::Frame {
            payload_len: Some(1)
        }
    );
    assert!(meta == one && out == [b'z', 0x00]);
    assert_eq!(bus.free_slots(), 4);
    assert_eq!(
        ok(deliver_copy(&mut bus, route, mark, &mut meta, &mut out))?,
        RxCopy::Empty
    );

    let tx = UZeroCopyTransportCore::reserve_loan(&mut bus, route, &three)?;
    assert_eq!(
        write_at(&mut bus, &tx, usize::MAX, b"x"),
        refused(UCode::OutOfRange)
    );
    assert_eq!(write_at(&mut bus, &tx, 3, b""), Ok(()));
    assert_eq!(bus.slot_mut(&tx)?, [0; 3]);
    Ok(())
}

/// The standard profile holds a full 2048-byte token. The box keeps it off the test stack.
#[test]
fn standard_profile_capacities_work_end_to_end() -> Outcome {
    let mut bus = Box::new(StandardBus::<1, 4>::new(ONE));
    let token = [b'j'; 2048];
    let reply: up_core::UUri = "/BB/1/1/0".parse()?;
    let method: up_core::UUri = "/AA/1/1/7".parse()?;
    let id = up_core::UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    let mut header = UAttributesRef::request(
        id,
        up_core::ReplyAddress::new(&reply)?,
        up_core::MethodAddress::new(&method)?,
        1000,
    )?;
    header.encoding = Some(EncodingId(1));
    header.token = Some(&token);
    header.validate(true)?;
    let view = header;
    let meta: StandardFrame = StandardFrame::for_len(&view, Some(4), WireFormatId(1))?;
    let setup = setup(RouteDirection::Bidirectional, 4)?;
    let route = UZeroCopyTransportCore::prepare_loan_route(&mut *bus, &meta, setup)?;
    ok(publish_copy(&mut *bus, route, &meta, Some(b"data")))?;
    let RxPoll::Frame(rx) = UZeroCopyTransportCore::try_receive_loan(&mut *bus, route, ALL)? else {
        return Err("no frame".into());
    };
    assert!(bus.lease_meta(&rx)?.attributes().token() == Some(&token[..]));
    ok(bus.return_loan(rx))
}

/// A codec that claims one byte more than there is room for.
struct Boastful;

impl USerializedWireCore for Boastful {
    type Message = usize;
    fn wire_format(&self) -> WireFormatId {
        WireFormatId(5)
    }
    fn encode(&self, claimed: &usize, out: &mut [u8]) -> Result<usize, UStatusCode> {
        self.write_into(claimed, out)
    }
    fn decode_into(&self, bytes: &[u8], out: &mut usize) -> Result<(), UStatusCode> {
        *out = bytes.len();
        Ok(())
    }
}

impl USerializedWireOwned for Boastful {
    fn decode(&self, bytes: &[u8]) -> Result<usize, UStatusCode> {
        Ok(bytes.len())
    }
}

impl UNativeWire for Boastful {
    type Native = usize;
    fn layout_id(&self) -> u32 {
        6
    }
    fn inspect(&self, bytes: &[u8]) -> Result<usize, UStatusCode> {
        match bytes {
            [] => refused(UCode::OutOfRange),
            [0] => refused(UCode::Ok),
            _ => Ok(bytes.len()),
        }
    }
    fn write_into(&self, claimed: &usize, out: &mut [u8]) -> Result<usize, UStatusCode> {
        if let Some(first) = out.first_mut() {
            *first = 0x41;
        }
        match claimed {
            9 => refused(UCode::OutOfRange),
            0 => refused(UCode::Ok),
            _ => Ok(*claimed),
        }
    }
}

#[test]
fn wire_helpers_refuse_what_a_codec_overstates() {
    for (claim, code) in [(3, UCode::Internal), (9, UCode::OutOfRange)] {
        let mut dst = [0xc3, 0x7e];
        assert_eq!(encode_checked(&Boastful, &claim, &mut dst), refused(code));
        assert_eq!(dst, [0, 0]);
        dst = [0xc3, 0x7e];
        assert_eq!(write_checked(&Boastful, &claim, &mut dst), refused(code));
        assert_eq!(dst, [0, 0]);
    }
    let mut out = [0; 4];
    assert_eq!(encode_checked(&Boastful, &4, &mut out), Ok(4));
    assert_eq!(
        encode_checked(&Boastful, &5, &mut out),
        refused(UCode::Internal)
    );
    assert_eq!(write_checked(&Boastful, &4, &mut out), Ok(4));
    assert_eq!(
        write_checked(&Boastful, &5, &mut out),
        refused(UCode::Internal)
    );
    assert_eq!(
        write_checked(&Boastful, &9, &mut out),
        refused(UCode::OutOfRange)
    );
    assert_eq!(inspect_checked(&Boastful, 6, &[1, 2]), Ok(2));
    assert_eq!(
        inspect_checked(&Boastful, 7, &[1, 2]),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(
        inspect_checked(&Boastful, 6, &[]),
        refused(UCode::OutOfRange)
    );
}

struct ViewCodec;

impl USerializedWireCore for ViewCodec {
    type Message = u8;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(0x21)
    }

    fn encode(&self, msg: &u8, out: &mut [u8]) -> Result<usize, UStatusCode> {
        let first = out.first_mut().ok_or(UCode::OutOfRange)?;
        *first = *msg;
        Ok(1)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut u8) -> Result<(), UStatusCode> {
        match bytes {
            [] => refused(UCode::InvalidArgument),
            [0] => refused(UCode::Ok),
            [v, ..] => {
                *out = *v;
                Ok(())
            }
        }
    }
}

impl USerializedWireLen for ViewCodec {
    fn encoded_len(&self, _message: &u8) -> Result<usize, UStatusCode> {
        Ok(1)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct CopyView<'a>(&'a [u8]);

impl<'a> USerializedWireView<'a> for ViewCodec {
    type View = CopyView<'a>;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(0x21)
    }

    fn decode_view(&self, bytes: &'a [u8]) -> Result<CopyView<'a>, UStatusCode> {
        match bytes {
            [] => refused(UCode::OutOfRange),
            [0] => refused(UCode::Ok),
            _ => Ok(CopyView(bytes)),
        }
    }
}

impl<'a> UNativeWireView<'a> for ViewCodec {
    type View = CopyView<'a>;

    fn layout_id(&self) -> u32 {
        0x33
    }

    fn inspect_view(&self, bytes: &'a [u8]) -> Result<CopyView<'a>, UStatusCode> {
        match bytes {
            [] => refused(UCode::OutOfRange),
            [0] => refused(UCode::Ok),
            _ => Ok(CopyView(bytes)),
        }
    }
}

/// Move-only (`!Copy`) view exercising `check_wire_format` and `check_view_layout`.
struct MoveOnlyLease<'a>(&'a [u8]);
struct LeaseCodec;

impl<'a> USerializedWireView<'a> for LeaseCodec {
    type View = MoveOnlyLease<'a>;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(0x22)
    }

    fn decode_view(&self, bytes: &'a [u8]) -> Result<MoveOnlyLease<'a>, UStatusCode> {
        Ok(MoveOnlyLease(bytes))
    }
}

impl<'a> UNativeWireView<'a> for LeaseCodec {
    type View = MoveOnlyLease<'a>;

    fn layout_id(&self) -> u32 {
        0x44
    }

    fn inspect_view(&self, bytes: &'a [u8]) -> Result<MoveOnlyLease<'a>, UStatusCode> {
        Ok(MoveOnlyLease(bytes))
    }
}

struct AlignEnv {
    header: usize,
    align: PowerOfTwoAlign,
}

impl WireEnvelope for AlignEnv {
    fn header_len(&self) -> usize {
        self.header
    }

    fn payload_align(&self) -> PowerOfTwoAlign {
        self.align
    }

    fn seal_in_place(
        &mut self,
        _header_slot: &mut [u8],
        _body: &[u8],
        _outer_len: usize,
    ) -> Result<(), UStatusCode> {
        Ok(())
    }
}

struct StubSpanVerifier {
    reply: Result<VerifiedSpan, UStatusCode>,
}

impl WireEnvelopeVerify for StubSpanVerifier {
    fn verify_span(&mut self, _bytes: &[u8]) -> Result<VerifiedSpan, UStatusCode> {
        self.reply
    }
}

struct FrameAttrCodec {
    with_encoding: bool,
    dirty_fail: Option<UStatusCode>,
}

impl USerializedWireCore for FrameAttrCodec {
    type Message = UAttributes<16, 128>;

    fn wire_format(&self) -> WireFormatId {
        WireFormatId(0x51)
    }

    fn encode(&self, _msg: &Self::Message, _out: &mut [u8]) -> Result<usize, UStatusCode> {
        Ok(0)
    }

    fn decode_into(&self, bytes: &[u8], out: &mut Self::Message) -> Result<(), UStatusCode> {
        let view = UAttributesRef {
            kind: Some(UMessageType::Publish),
            encoding: self.with_encoding.then_some(EncodingId(7)),
            token: (!bytes.is_empty()).then_some(bytes),
            ..UAttributesRef::empty()
        };
        let _ = out.copy_from_raw_ref(&view);
        if let Some(code) = self.dirty_fail {
            return Err(code);
        }
        Ok(())
    }
}

#[test]
fn wire_views_in_place_checked_and_envelope_extent_enforce_contracts() -> Outcome {
    let mut dst = 0xAAu8;
    assert_eq!(ViewCodec.encoded_len(&7), Ok(1));
    assert_eq!(
        decode_into_checked(&ViewCodec, WireFormatId(0x21), &[7], &mut dst),
        Ok(())
    );
    assert_eq!(dst, 7);
    // Format mismatch and Ok-on-error normalization preserve `dst`.
    assert_eq!(
        decode_into_checked(&ViewCodec, WireFormatId(0x99), &[9], &mut dst),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(
        decode_into_checked(&ViewCodec, WireFormatId(0x21), &[0], &mut dst),
        refused(UCode::Internal)
    );
    assert_eq!(dst, 7);

    // Borrowed Copy views (serialized & native)
    assert_eq!(
        decode_view_checked(&ViewCodec, WireFormatId(0x21), &[1, 2]),
        Ok(CopyView(&[1, 2]))
    );
    assert_eq!(
        decode_view_checked(&ViewCodec, WireFormatId(0x20), &[1, 2]),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(
        decode_view_checked(&ViewCodec, WireFormatId(0x21), &[0]),
        refused(UCode::Internal)
    );

    assert_eq!(
        inspect_view_checked(&ViewCodec, 0x33, &[3, 4]),
        Ok(CopyView(&[3, 4]))
    );
    assert_eq!(
        inspect_view_checked(&ViewCodec, 0x34, &[3, 4]),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(
        inspect_view_checked(&ViewCodec, 0x33, &[0]),
        refused(UCode::Internal)
    );

    // Move-only view pre-checks
    check_wire_format(&LeaseCodec, WireFormatId(0x22))?;
    assert_eq!(
        check_wire_format(&LeaseCodec, WireFormatId(0x21)),
        refused(UCode::InvalidArgument)
    );
    let lease = LeaseCodec.decode_view(b"abc")?;
    assert_eq!(lease.0, b"abc");

    check_view_layout(&LeaseCodec, 0x44)?;
    assert_eq!(
        check_view_layout(&LeaseCodec, 0x45),
        refused(UCode::InvalidArgument)
    );
    let nat_lease = LeaseCodec.inspect_view(b"xyz")?;
    assert_eq!(nat_lease.0, b"xyz");

    // Free wire_outer_extent & NoEnvelope
    let align_8 = PowerOfTwoAlign::new(8).ok_or("align 8")?;
    let align_8192 = PowerOfTwoAlign::new(8192).ok_or("align 8192")?;
    let e32_a8 = AlignEnv {
        header: 32,
        align: align_8,
    };
    assert_eq!(wire_outer_extent(&e32_a8, 16), Ok(48));
    let e12_a8 = AlignEnv {
        header: 12,
        align: align_8,
    };
    assert_eq!(wire_outer_extent(&e12_a8, 16), Ok(32));
    let bad_huge = AlignEnv {
        header: 12,
        align: align_8192,
    };
    assert_eq!(
        wire_outer_extent(&bad_huge, 16),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(
        wire_outer_extent(&e32_a8, usize::MAX),
        refused(UCode::OutOfRange)
    );
    #[cfg(target_pointer_width = "64")]
    assert_eq!(
        wire_outer_extent(&e32_a8, usize::try_from(u32::MAX)?),
        refused(UCode::OutOfRange)
    );

    let mut plain = NoEnvelope;
    assert_eq!(plain.header_len(), 0);
    assert_eq!(plain.payload_align(), PowerOfTwoAlign::ONE);
    assert_eq!(wire_outer_extent(&plain, 10), Ok(10));
    assert_eq!(plain.seal_in_place(&mut [], b"hi", 2), Ok(()));
    assert_eq!(
        plain.seal_in_place(&mut [0], b"hi", 2),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(
        plain.verify_span(b"hello"),
        Ok(VerifiedSpan::Payload { offset: 0, len: 5 })
    );

    // open_native_view: Value, HeaderOnly, overclaim, OK-on-error normalization, layout mismatch
    let mut v_ok = StubSpanVerifier {
        reply: Ok(VerifiedSpan::Payload { offset: 2, len: 2 }),
    };
    assert_eq!(
        open_native_view(&mut v_ok, &ViewCodec, 0x33, &[0xAA, 0xBB, 5, 6]),
        Ok(VerifiedView::Value(CopyView(&[5, 6])))
    );
    assert_eq!(
        open_native_view(&mut v_ok, &ViewCodec, 0x34, &[0xAA, 0xBB, 5, 6]),
        refused(UCode::InvalidArgument)
    );
    let mut v_hdr = StubSpanVerifier {
        reply: Ok(VerifiedSpan::HeaderOnly(UCode::PermissionDenied.into())),
    };
    assert_eq!(
        open_native_view(&mut v_hdr, &ViewCodec, 0x33, &[0]),
        Ok(VerifiedView::HeaderOnly(UCode::PermissionDenied.into()))
    );
    let mut v_over = StubSpanVerifier {
        reply: Ok(VerifiedSpan::Payload { offset: 3, len: 4 }),
    };
    assert_eq!(
        open_native_view(&mut v_over, &ViewCodec, 0x33, &[1, 2, 3, 4]),
        refused(UCode::Internal)
    );
    let mut v_zero_err = StubSpanVerifier {
        reply: Err(UCode::Ok.into()),
    };
    assert_eq!(
        open_native_view(&mut v_zero_err, &ViewCodec, 0x33, &[1, 2]),
        refused(UCode::Internal)
    );

    // FrameMeta::decode_attributes_into preserves encoding <-> payload_len invariant on every exit.
    let mut meta = FrameMeta::<16, 128>::empty_raw();
    let enc_codec = FrameAttrCodec {
        with_encoding: true,
        dirty_fail: None,
    };
    let no_enc_codec = FrameAttrCodec {
        with_encoding: false,
        dirty_fail: None,
    };
    meta.decode_attributes_into(&enc_codec, b"secret-a", Some(24))?;
    assert_eq!(meta.payload_len(), Some(24));
    assert_eq!(meta.wire_format(), WireFormatId(0x51));
    assert_eq!(meta.attributes().encoding(), Some(EncodingId(7)));
    assert_eq!(meta.attributes().token(), Some(&b"secret-a"[..]));

    // Preflight > u32::MAX leaves existing valid FrameMeta untouched.
    #[cfg(target_pointer_width = "64")]
    {
        assert_eq!(
            meta.decode_attributes_into(&enc_codec, b"other", Some(u32::MAX as usize + 1)),
            refused(UCode::OutOfRange)
        );
        assert_eq!(meta.payload_len(), Some(24));
        assert_eq!(meta.attributes().token(), Some(&b"secret-a"[..]));
    }

    // Mismatch: decoded encoding present with payload_len == None -> clears self (wipes token).
    assert_eq!(
        meta.decode_attributes_into(&enc_codec, b"leaked!", None),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(meta.payload_len(), None);
    assert_eq!(meta.wire_format(), WireFormatId(0));
    assert_eq!(meta.attributes().encoding(), None);
    assert_eq!(meta.attributes().token(), None);

    // Valid absent payload + absent encoding succeeds.
    meta.decode_attributes_into(&no_enc_codec, b"hdr-only", None)?;
    assert_eq!(meta.payload_len(), None);
    assert_eq!(meta.wire_format(), WireFormatId(0x51));
    assert_eq!(meta.attributes().encoding(), None);
    assert_eq!(meta.attributes().token(), Some(&b"hdr-only"[..]));

    // Mismatch: decoded encoding absent with payload_len == Some(8) -> clears self.
    assert_eq!(
        meta.decode_attributes_into(&no_enc_codec, b"bad-tok", Some(8)),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(meta.payload_len(), None);
    assert_eq!(meta.attributes().encoding(), None);
    assert_eq!(meta.attributes().token(), None);

    // Dirty codec mutates encoding+token then fails with raw UCode::Ok -> cleared & normalized to Internal.
    let dirty_codec = FrameAttrCodec {
        with_encoding: true,
        dirty_fail: Some(UCode::Ok.into()),
    };
    assert_eq!(
        meta.decode_attributes_into(&dirty_codec, b"dirty-tok", Some(8)),
        refused(UCode::Internal)
    );
    assert_eq!(meta.payload_len(), None);
    assert_eq!(meta.wire_format(), WireFormatId(0));
    assert_eq!(meta.attributes().encoding(), None);
    assert_eq!(meta.attributes().token(), None);
    Ok(())
}

#[test]
fn zero_on_an_error_channel_means_internal() -> Outcome {
    let mut out = [0xff; 2];
    assert_eq!(
        encode_checked(&Boastful, &0, &mut out),
        refused(UCode::Internal)
    );
    assert_eq!(out, [0; 2]);
    out.fill(0xff);
    assert_eq!(
        write_checked(&Boastful, &0, &mut out),
        refused(UCode::Internal)
    );
    assert_eq!(out, [0; 2]);
    assert_eq!(
        inspect_checked(&Boastful, 6, &[0]),
        refused(UCode::Internal)
    );
    let (pool, route) = bus()?;
    let mut broken = Flaky(pool, [0; 4], 3);
    let tx = broken.reserve_loan(route, &frame(Some(4), 2)?)?;
    assert_eq!(
        write_at(&mut broken, &tx, 0, b"lane"),
        refused(UCode::Internal)
    );
    assert_eq!(broken.0.slot_mut(&tx)?, [0; 4]);
    ok(broken.abort_loan(tx))?;
    Ok(())
}

#[test]
fn preparation_checks_addresses_without_requiring_a_message_id() -> Outcome {
    let mut pool = Loopback::<1, 8, 16, 128>::new(ONE);
    let setup = setup(RouteDirection::ReceiveOnly, 4)?;
    let wildcard = up_core::UUri::any();
    let bad = up_core::UUri::from_packed_fields(
        up_core::AuthorityName::empty(),
        up_core::EntityId::from_parts(1, 0),
        1,
        0,
    );
    for (source, sink) in [
        (None, None),
        (Some(&wildcard), None),
        (Some(&bad), None),
        (Some(&TOPIC), Some(&bad)),
    ] {
        let template = Frame::for_len(
            &UAttributesRef {
                source,
                sink,
                id: None,
                ..header(false)
            },
            None,
            WireFormatId(2),
        )?;
        assert_eq!(
            pool.prepare_loan_route(&template, setup),
            refused(UCode::InvalidArgument)
        );
    }
    let filter = Frame::for_len(
        &UAttributesRef {
            id: None,
            sink: Some(&wildcard),
            ..header(false)
        },
        None,
        WireFormatId(2),
    )?;
    let route = pool.prepare_loan_route(&filter, setup)?;
    assert_eq!(route.index(), 0);
    assert_eq!(route.generation(), 0);
    Ok(())
}

struct Layout<const SIZE: usize, const ALIGN: usize, const INITIALIZED: usize>;

impl<const S: usize, const A: usize, const I: usize> UpNativeLayout for Layout<S, A, I> {
    const LAYOUT_ID: u32 = 1;
    const SIZE: usize = S;
    const ALIGN: usize = A;
    const LITTLE_ENDIAN: bool = true;
    const GENERATION: u32 = 1;
    const INITIALIZED: usize = I;
}

#[test]
fn a_layout_is_admitted_only_when_it_fits() {
    type Word = Layout<12, 4, 9>;
    const _: () = assert!(layout_admits::<Word>(12, 4));
    assert!(!layout_admits::<Word>(11, 4));
    assert!(!layout_admits::<Word>(12, 2));
    assert!(layout_admits::<Word>(12, 4));
    assert!(layout_admits::<Layout<16, 8, 12>>(16, 8));
    assert!(layout_admits::<Layout<16, 8, 12>>(20, 64));
    assert!(!layout_admits::<Layout<16, 8, 12>>(15, 8));
    assert!(!layout_admits::<Layout<16, 8, 12>>(16, 4));
    assert!(!layout_admits::<Layout<16, 8, 12>>(16, 0));
    assert!(!layout_admits::<Layout<16, 8, 17>>(32, 8));
    assert!(!layout_admits::<Layout<16, 6, 16>>(32, 12));
    assert!(!layout_admits::<Layout<16, 0, 16>>(32, 8));
    // ZST layout admission (`SIZE == 0, INITIALIZED == 0`)
    assert!(layout_admits::<Layout<0, 1, 0>>(0, 1));
    assert!(layout_admits::<Layout<0, 8, 0>>(0, 8));
    assert!(!layout_admits::<Layout<0, 8, 0>>(0, 4));
    assert!(!layout_admits::<Layout<0, 8, 1>>(8, 8));
    for len in [0, 11, 12, 13, usize::MAX] {
        for align in [0, 1, 2, 3, 4, 8, 12, usize::MAX] {
            let expected = len >= 12 && align != 0 && align % 4 == 0;
            assert_eq!(layout_admits::<Word>(len, align), expected);
            assert!(!layout_admits::<Layout<12, 4, 13>>(len, align));
            assert!(!layout_admits::<Layout<12, 3, 9>>(len, align));
        }
    }
}

// basics/uattributes_uuid_validation.feature SHA-256 6c274bc222a204ffda8085b47744dab7779a67436b0af890cda86b66916c73a9
const SEALED: [(&str, u8, u8); 19] = [
    ("00000000-0001-0000-8000-0000000000ab", 0, 2),
    ("00000000-0001-1000-8000-0000000000ab", 1, 2),
    ("00000000-0001-2000-8000-0000000000ab", 2, 2),
    ("00000000-0001-3000-8000-0000000000ab", 3, 2),
    ("00000000-0001-4000-8000-0000000000ab", 4, 2),
    ("00000000-0001-5000-8000-0000000000ab", 5, 2),
    ("00000000-0001-6000-8000-0000000000ab", 6, 2),
    ("00000000-0001-8000-8000-0000000000ab", 8, 2),
    ("00000000-0001-9000-8000-0000000000ab", 9, 2),
    ("00000000-0001-a000-8000-0000000000ab", 10, 2),
    ("00000000-0001-b000-8000-0000000000ab", 11, 2),
    ("00000000-0001-c000-8000-0000000000ab", 12, 2),
    ("00000000-0001-d000-8000-0000000000ab", 13, 2),
    ("00000000-0001-e000-8000-0000000000ab", 14, 2),
    ("00000000-0001-f000-8000-0000000000ab", 15, 2),
    ("00000000-0001-7000-0000-0000000000ab", 7, 0),
    ("00000000-0001-7000-4000-0000000000ab", 7, 1),
    ("00000000-0001-7000-c000-0000000000ab", 7, 3),
    ("00000000-0001-7000-8000-0000000000ab", 7, 2),
];

use up_core::attributes::UAttributesValidationError as Reason;
use up_core::transport::UOwnedTransportCore as Owned;
use up_core::{UZeroCopyTransportCore as Z, UUID};

#[test]
fn sealed_uuid_send_matrix() -> Outcome {
    for (text, version, variant) in SEALED {
        let id = UUID::parse_hyphenated(text.as_bytes())?;
        assert_eq!((id.version(), id.variant()), (version, variant));
        let valid = version == 7 && variant == 2;
        assert_eq!(id.is_uprotocol(), valid);
        let strict = UUID::parse_uprotocol(text.as_bytes());
        if valid {
            assert_eq!(strict, Ok(id));
        } else {
            assert_eq!(
                strict,
                Err(if version == 7 {
                    up_core::uuid::UuidError::WrongVariant
                } else {
                    up_core::uuid::UuidError::WrongVersion
                })
            );
        }
        for payload in [None, Some(&b""[..]), Some(&b"A"[..])] {
            let len = payload.map(<[u8]>::len);
            let mut h = header(payload.is_some());
            h.id = Some(id);
            assert_eq!(
                h.validate(payload.is_some()),
                if valid {
                    Ok(())
                } else {
                    Err(Reason::InvalidId)
                }
            );
            let format = WireFormatId(2);
            let meta = Frame::for_len(&h, len, format)?;
            assert_eq!(Frame::describe(&h, payload, format)?, meta);
            let owner = UAttributes::from_ref(&h)?;
            Frame::check_attributes_len(&owner, len)?;
            assert_eq!(Frame::from_attributes(owner, len, format)?, meta);
            let mut corrected = h;
            corrected.id = Some(UUID::from_words(0x17000, 0x8000_0000_0000_00ab));
            let good = Frame::describe(&corrected, payload, format)?;
            good.validate_for_send()?;
            for path in 0..4 {
                exercise_path(path, &meta, &good, payload, valid)?;
            }
            if !valid {
                let (bus, route) = bus()?;
                let mut spy = Flaky(bus, [0; 4], 0);
                assert_eq!(
                    publish_copy(&mut spy, route, &meta, payload),
                    Err(
                        CommitRefused::new(UCode::InvalidArgument.into(), Exposure::NotExposed)
                            .ok_or("zero refusal")?
                    )
                );
                assert_eq!(spy.1, [0; 4]);
            }
        }
    }
    Ok(())
}

fn exercise_path(
    path: u8,
    meta: &Frame,
    good: &Frame,
    payload: Option<&[u8]>,
    valid: bool,
) -> Outcome {
    let (mut bus, route) = bus()?;
    let len = payload.map(<[u8]>::len);
    let mut ticket = if path == 3 {
        Some(Owned::reserve_owned(&mut bus, route, len)?)
    } else {
        None
    };
    let mark = Z::loan_drain_mark(&bus);
    let credit = bus.free_slots();
    let invalid = UStatusCode::from(UCode::InvalidArgument);
    for m in [meta, good] {
        let sending: Result<(), SettledCommitError> = match path {
            0 => UTransportCore::send(&mut bus, route, m, payload),
            1 => match publish_copy(&mut bus, route, m, payload) {
                Ok(()) => Ok(()),
                Err(err) => Err(err
                    .into_settled()
                    .map_err(|_| "unexpected retained ticket")?),
            },
            2 => match Z::reserve_loan(&mut bus, route, m) {
                Err(e) => {
                    Err(SettledCommitError::new(e, Exposure::NotExposed).ok_or("zero refusal")?)
                }
                Ok(tx) => {
                    assert_eq!(tx.generation(), 0);
                    if let Some(bytes) = payload {
                        write_at(&mut bus, &tx, 0, bytes)?;
                    }
                    match Z::commit_loan(&mut bus, tx, m.payload_len()) {
                        Ok(()) => Ok(()),
                        Err(err) => Err(err
                            .into_settled()
                            .map_err(|_| "unexpected retained ticket")?),
                    }
                }
            },
            _ => {
                let tx = ticket.take().ok_or("ticket missing")?;
                let identity = (tx.origin(), tx.slot(), tx.generation(), tx.capacity());
                match Owned::handoff(&mut bus, tx, m, payload) {
                    Ok(()) => Ok(()),
                    Err(r) => {
                        let error = SettledCommitError::new(r.status(), r.exposure())
                            .ok_or("zero refusal")?;
                        let tx = r.into_reservation().ok_or("ticket lost")?;
                        assert_eq!(
                            identity,
                            (tx.origin(), tx.slot(), tx.generation(), tx.capacity())
                        );
                        assert!(bus.slot_mut(&tx)?.iter().all(|&b| b == 0));
                        ticket = Some(tx);
                        Err(error)
                    }
                }
            }
        };
        if valid || core::ptr::eq(m, good) {
            sending?;
            break;
        }
        assert_eq!(
            sending,
            Err(SettledCommitError::new(invalid, Exposure::NotExposed).ok_or("zero refusal")?)
        );
        assert_eq!((Z::loan_drain_mark(&bus), bus.free_slots()), (mark, credit));
        let fresh = Z::loan_drain_mark(&bus);
        assert_eq!(Z::try_receive_loan(&mut bus, route, fresh)?, RxPoll::Empty);
    }
    let after = Z::loan_drain_mark(&bus);
    assert_ne!(after, mark);
    let RxPoll::Frame(rx) = Z::try_receive_loan(&mut bus, route, after)? else {
        return Err("no delivery".into());
    };
    assert_eq!(bus.view(&rx)?, payload);
    assert_eq!(bus.lease_meta(&rx)?, good);
    ok(bus.return_loan(rx))?;
    assert_eq!(Z::try_receive_loan(&mut bus, route, after)?, RxPoll::Empty);
    let _report = bus.service(1)?;
    assert_eq!(bus.free_slots(), 4);
    Ok(())
}

#[test]
fn faults_precede_capacity_and_do_not_consume_owned_custody() -> Outcome {
    let (mut pool, route) = bus()?;
    let method: up_core::UUri = "/AA/1/1/7".parse()?;
    let reply: up_core::UUri = "/BB/1/1/0".parse()?;
    let response = UAttributesRef {
        kind: Some(UMessageType::Response),
        source: Some(&method),
        sink: Some(&reply),
        request_id: Some(UUID::from_words(0, 0)),
        ..header(true)
    };
    assert_eq!(response.validate(true), Err(Reason::InvalidRequestId));
    let malformed = up_core::UUri::any();
    let mut spy = Flaky(bus()?.0, [0; 4], 0);
    for bad in [
        response,
        UAttributesRef {
            id: None,
            ..header(true)
        },
        UAttributesRef {
            kind: None,
            ..header(true)
        },
        UAttributesRef {
            source: Some(&malformed),
            ..header(true)
        },
        UAttributesRef {
            traceparent: Some(b"bad"),
            ..header(true)
        },
        UAttributesRef {
            priority: 99,
            ..header(true)
        },
        UAttributesRef {
            token: Some(b""),
            ..header(true)
        },
    ] {
        let m = Frame::for_len(&bad, Some(1), WireFormatId(2))?;
        assert_eq!(m.validate_for_send(), refused(UCode::InvalidArgument));
        assert_eq!(
            publish_copy(&mut spy, route, &m, Some(b"A")),
            Err(
                CommitRefused::new(UCode::InvalidArgument.into(), Exposure::NotExposed)
                    .ok_or("zero refusal")?
            )
        );
        assert_eq!(
            Z::reserve_loan(&mut pool, route, &m),
            refused(UCode::InvalidArgument)
        );
        assert_eq!(pool.free_slots(), 4);
        let tx = Owned::reserve_owned(&mut pool, route, Some(1))?;
        pool.slot_mut(&tx)?.copy_from_slice(b"Z");
        let r = Owned::handoff(&mut pool, tx, &m, Some(b"A"))
            .err()
            .ok_or("admitted")?;
        assert_eq!(
            (r.status(), r.exposure()),
            (UCode::InvalidArgument.into(), Exposure::NotExposed)
        );
        let tx = r.into_reservation().ok_or("lost custody")?;
        assert_eq!(pool.slot_mut(&tx)?, b"Z");
        ok(Owned::abort_owned(&mut pool, tx))?;
    }
    assert_eq!(spy.1, [0; 4]);
    let invalid = Frame::for_len(
        &UAttributesRef {
            id: None,
            ..header(false)
        },
        None,
        WireFormatId(2),
    )?;
    let badroute = RouteHandle::new(ONE, 77, 0);
    assert_eq!(
        Z::reserve_loan(&mut pool, badroute, &invalid),
        refused(UCode::NotFound)
    );
    let rx = Z::prepare_loan_route(&mut pool, &invalid, setup(RouteDirection::ReceiveOnly, 1)?)?;
    assert_eq!(
        Z::reserve_loan(&mut pool, rx, &invalid),
        refused(UCode::FailedPrecondition)
    );
    pool.close_route(rx)?;
    assert_eq!(
        Z::reserve_loan(&mut pool, rx, &invalid),
        refused(UCode::NotFound)
    );
    let good = frame(None, 2)?;
    for _ in 0..4 {
        let _ticket = Z::reserve_loan(&mut pool, route, &good)?;
    }
    assert_eq!(
        Z::reserve_loan(&mut pool, route, &invalid),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(
        Z::reserve_loan(&mut pool, route, &frame(Some(33), 2)?),
        refused(UCode::InvalidArgument)
    );
    assert_eq!(
        Z::reserve_loan(&mut pool, route, &good),
        refused(UCode::ResourceExhausted)
    );
    let mut full = Flaky(pool, [0; 4], 0);
    for name in [route, rx, badroute] {
        assert_eq!(
            publish_copy(&mut full, name, &invalid, None),
            Err(
                CommitRefused::new(UCode::InvalidArgument.into(), Exposure::NotExposed)
                    .ok_or("zero refusal")?
            )
        );
    }
    assert_eq!(full.1, [0; 4]);
    Ok(())
}

#[test]
fn delivery_validates_before_writing_and_late_return_preserves_outputs() -> Outcome {
    let (mut pool, route) = bus()?;
    let good = frame(Some(3), 2)?;
    for mode in [1, 2] {
        ok(publish_copy(&mut pool, route, &good, Some(b"abc")))?;
        let mut port = Flaky(pool, [0; 4], mode);
        let mut out = frame(None, 1)?;
        let mut buf = [0xAA; 3];
        let result = deliver_copy(&mut port, route, ALL, &mut out, &mut buf);
        if mode == 1 {
            let Err(DeliveryError::Retained(status, rx)) = result else {
                return Err("expected retained invalid view".into());
            };
            assert_eq!(status, UCode::InvalidArgument.into());
            ok(port.return_loan(rx))?;
            assert_eq!(out, frame(None, 1)?);
            assert_eq!(buf, [0xAA; 3]);
        } else {
            assert_eq!(
                result,
                Err(DeliveryError::Return(ReturnRefused::consumed(
                    UCode::DataLoss.into()
                )))
            );
            assert_eq!(out, good);
            assert_eq!(buf, *b"abc");
        }
        pool = port.0;
        assert_eq!(pool.free_slots(), 4);
    }
    let tx = Owned::reserve_owned(&mut pool, route, Some(3))?;
    assert_eq!(
        Z::commit_loan(&mut pool, tx, Some(3)),
        Err(
            CommitRefused::new(UCode::InvalidArgument.into(), Exposure::NotExposed)
                .ok_or("zero refusal")?
        )
    );
    assert_eq!(pool.free_slots(), 4);
    let tx = Owned::reserve_owned(&mut pool, route, Some(3))?;
    ok(Owned::handoff(&mut pool, tx, &good, Some(b"abc")))?;
    let mut out = frame(None, 1)?;
    let mut buf = [0xAA; 2];
    assert_eq!(
        Owned::try_receive_owned(&mut pool, route, ALL, &mut out, &mut buf),
        refused(UCode::ResourceExhausted)
    );
    assert_eq!(buf, [0xAA; 2]);
    assert_eq!(out, frame(None, 1)?);
    let mut wide = [0; 3];
    assert_eq!(
        Owned::try_receive_owned(&mut pool, route, ALL, &mut out, &mut wide)?,
        RxCopy::Frame {
            payload_len: Some(3)
        }
    );
    assert_eq!(wide, *b"abc");
    assert_eq!(out, good);
    Ok(())
}

#[test]
fn capacity_is_part_of_every_writer_lookup() -> Outcome {
    let route = RouteHandle::new(ONE, 0, 0);
    for capacity in [0, 4, 16] {
        let forged = || TxReservation::issue(ONE, 0, 0, capacity);
        let mut table = LeaseTable::<1>::new(ONE);
        let tx = table.reserve(route, 8)?;
        assert_eq!(
            table.reserved(&forged()),
            refused(UCode::FailedPrecondition)
        );
        assert_eq!(
            table.commit(forged(), 4).map_err(|e| e.status()),
            refused(UCode::FailedPrecondition)
        );
        assert_eq!(
            table.abort(forged()).map_err(|e| e.status()),
            refused(UCode::FailedPrecondition)
        );
        assert_eq!(table.reserved(&tx)?, (route, 8));
        assert_eq!((table.free_slots(), table.drain_mark()), (0, DrainMark(0)));
        ok(table.commit(tx, 8))?;
        assert_eq!(table.drain_mark(), DrainMark(1));
        let rx = table.take_ready(route, ALL).ok_or("missing frame")?;
        ok(table.release(rx))?;
        assert_eq!(table.free_slots(), 1);

        let (mut bus, route) = bus()?;
        let original = frame(Some(8), 2)?;
        let tx = bus.reserve_loan(route, &original)?;
        bus.slot_mut(&tx)?.copy_from_slice(b"original");
        assert_eq!(bus.slot_mut(&forged()), refused(UCode::FailedPrecondition));
        assert_eq!(
            bus.commit_loan(forged(), Some(4)),
            Err(
                CommitRefused::new(UCode::FailedPrecondition.into(), Exposure::NotExposed)
                    .ok_or("zero refusal")?
            )
        );
        assert_eq!(
            bus.abort_loan(forged()).map_err(|e| e.status()),
            refused(UCode::FailedPrecondition)
        );
        assert_eq!((bus.free_slots(), bus.loan_drain_mark()), (3, DrainMark(0)));
        assert_eq!(bus.slot_mut(&tx)?, b"original");
        ok(bus.commit_loan(tx, Some(8)))?;
        let RxPoll::Frame(rx) = bus.try_receive_loan(route, ALL)? else {
            return Err("missing frame".into());
        };
        assert_eq!(bus.lease_meta(&rx)?, &original);
        assert_eq!(bus.view(&rx)?, Some(&b"original"[..]));
        ok(bus.return_loan(rx))?;
        assert_eq!((bus.free_slots(), bus.loan_drain_mark()), (4, DrainMark(1)));

        let (mut bus, route) = self::bus()?;
        let tx = bus.reserve_owned(route, Some(8))?;
        bus.slot_mut(&tx)?.copy_from_slice(b"original");
        let refusal = bus
            .handoff(forged(), &original, Some(b"replaced"))
            .err()
            .ok_or("forged handoff")?;
        assert_eq!(refusal.status(), UCode::FailedPrecondition.into());
        assert_eq!(refusal.exposure(), Exposure::NotExposed);
        assert_eq!(refusal.into_reservation(), Some(forged()));
        assert_eq!(
            bus.abort_owned(forged()).map_err(|e| e.status()),
            refused(UCode::FailedPrecondition)
        );
        assert_eq!(bus.slot_mut(&tx)?, b"original");
        assert_eq!(
            (bus.free_slots(), bus.owned_drain_mark()),
            (3, DrainMark(0))
        );
        ok(bus.handoff(tx, &original, Some(b"original")))?;
        assert_eq!(bus.owned_drain_mark(), DrainMark(1));
    }
    Ok(())
}

#[test]
fn handoff_cannot_replace_a_loan_header() -> Outcome {
    let (mut bus, route) = bus()?;
    let a = frame(Some(8), 2)?;
    let mut h = header(true);
    h.id = Some(up_core::UUID::from_words(
        0x0190_0000_0000_7abc,
        0x8000_0000_0000_0002,
    ));
    let b = Frame::for_len(&h, Some(8), WireFormatId(2))?;
    b.validate_for_send()?;
    assert_ne!(a, b);
    let tx = bus.reserve_loan(route, &a)?;
    bus.slot_mut(&tx)?.copy_from_slice(b"original");
    let refusal = bus
        .handoff(tx, &b, Some(b"replaced"))
        .err()
        .ok_or("overwrote loan")?;
    assert_eq!(refusal.status(), UCode::FailedPrecondition.into());
    assert_eq!(refusal.exposure(), Exposure::NotExposed);
    assert_eq!(
        (bus.free_slots(), bus.owned_drain_mark()),
        (3, DrainMark(0))
    );
    let tx = refusal.into_reservation().ok_or("lost ticket")?;
    assert_eq!(
        (tx.origin(), tx.slot(), tx.generation(), tx.capacity()),
        (ONE, 0, 0, 8)
    );
    assert_ne!(tx, TxReservation::issue(ONE, 0, 0, 8));
    assert_eq!(bus.slot_mut(&tx)?, b"original");
    ok(bus.commit_loan(tx, Some(8)))?;
    let RxPoll::Frame(rx) = bus.try_receive_loan(route, ALL)? else {
        return Err("missing frame".into());
    };
    assert_eq!(bus.lease_meta(&rx)?, &a);
    assert_eq!(bus.view(&rx)?, Some(&b"original"[..]));
    ok(bus.return_loan(rx))?;
    assert_eq!(bus.try_receive_loan(route, ALL)?, RxPoll::Empty);
    assert_eq!((bus.free_slots(), bus.loan_drain_mark()), (4, DrainMark(1)));
    Ok(())
}

#[test]
fn owned_reservations_bind_presence_even_at_zero() -> Outcome {
    let (mut bus, route) = bus()?;
    for (len, wrong) in [(None, Some(0)), (Some(0), None), (Some(8), None)] {
        let tx = bus.reserve_owned(route, len)?;
        let mark = bus.owned_drain_mark();
        let refusal = bus
            .handoff(tx, &frame(wrong, 2)?, wrong.map(|_| &b""[..]))
            .err()
            .ok_or("wrong presence")?;
        assert_eq!(refusal.status(), UCode::InvalidArgument.into());
        assert_eq!(refusal.exposure(), Exposure::NotExposed);
        assert_eq!((bus.free_slots(), bus.owned_drain_mark()), (3, mark));
        let actual = len.map(|_| 0);
        let meta = frame(actual, 2)?;
        ok(bus.handoff(
            refusal.into_reservation().ok_or("lost")?,
            &meta,
            actual.map(|_| &b""[..]),
        ))?;
        let RxPoll::Frame(rx) = bus.try_receive_loan(route, ALL)? else {
            return Err("missing frame".into());
        };
        assert_eq!(bus.lease_meta(&rx)?, &meta);
        assert_eq!(bus.view(&rx)?, actual.map(|_| &b""[..]));
        ok(bus.return_loan(rx))?;
    }
    Ok(())
}

#[test]
fn refusal_construction_preserves_signed_status_and_ticket_custody() -> Outcome {
    let issue = || TxReservation::issue(ONE, 7, 3, 48);
    for exposure in [Exposure::NotExposed, Exposure::Uncertain] {
        let ok = UStatusCode::from(UCode::Ok);
        assert_eq!(CommitRefused::new(ok, exposure), None);
        assert_eq!(HandoffRefused::new(ok, exposure, None), Err(None));
        assert_eq!(
            HandoffRefused::new(ok, exposure, Some(issue())),
            Err(Some(issue()))
        );
        for raw in [i32::MIN, -42, 1, 17, i32::MAX] {
            let status = UStatusCode::from_raw(raw);
            let err = CommitRefused::new(status, exposure).ok_or("nonzero rejected")?;
            assert_eq!((err.status().raw_code(), err.exposure()), (raw, exposure));
            let spent = HandoffRefused::new(status, exposure, None).map_err(|_| "spent")?;
            assert_eq!(
                (spent.status().raw_code(), spent.exposure()),
                (raw, exposure)
            );
            assert_eq!(spent.into_reservation(), None);
            let live = HandoffRefused::new(status, exposure, Some(issue()));
            if exposure == Exposure::Uncertain {
                assert_eq!(live, Err(Some(issue())));
            } else {
                let kept = live.map_err(|_| "lost ticket")?;
                assert_eq!((kept.status(), kept.exposure()), (status, exposure));
                assert_eq!(kept.into_reservation(), Some(issue()));
            }
        }
    }

    // Public fail-closed pre-exposure helpers preserve nonzero signed statuses
    // and live tickets while mapping malformed OK to Internal.
    let ok = UStatusCode::from(UCode::Ok);
    let ok_commit = CommitRefused::not_exposed(ok);
    assert_eq!(
        (ok_commit.status(), ok_commit.exposure()),
        (UCode::Internal.into(), Exposure::NotExposed)
    );
    let ok_handoff_none = HandoffRefused::not_exposed(ok, None);
    assert_eq!(
        (ok_handoff_none.status(), ok_handoff_none.exposure()),
        (UCode::Internal.into(), Exposure::NotExposed)
    );
    assert_eq!(ok_handoff_none.into_reservation(), None);
    let ok_handoff_live = HandoffRefused::not_exposed(ok, Some(issue()));
    assert_eq!(
        (ok_handoff_live.status(), ok_handoff_live.exposure()),
        (UCode::Internal.into(), Exposure::NotExposed)
    );
    assert_eq!(ok_handoff_live.into_reservation(), Some(issue()));
    for raw in [i32::MIN, -42, 1, 17, i32::MAX] {
        let status = UStatusCode::from_raw(raw);
        let commit = CommitRefused::not_exposed(status);
        assert_eq!(
            (commit.status().raw_code(), commit.exposure()),
            (raw, Exposure::NotExposed)
        );
        let spent = HandoffRefused::not_exposed(status, None);
        assert_eq!(
            (spent.status().raw_code(), spent.exposure()),
            (raw, Exposure::NotExposed)
        );
        assert_eq!(spent.into_reservation(), None);
        let kept = HandoffRefused::not_exposed(status, Some(issue()));
        assert_eq!(
            (kept.status().raw_code(), kept.exposure()),
            (raw, Exposure::NotExposed)
        );
        assert_eq!(kept.into_reservation(), Some(issue()));
    }
    Ok(())
}

#[test]
fn fixed_checks_the_requested_length_below_the_route_ceiling() -> Outcome {
    let mut bus = Loopback::<1, 64, 16, 128>::new(ONE);
    let meta = frame(Some(48), 2)?;
    let route = bus.prepare_loan_route(
        &meta,
        setup(RouteDirection::Bidirectional, 64)?.with_sizing(PayloadSizing::Fixed),
    )?;
    for written in [47, 49, 48] {
        let tx = bus.reserve_loan(route, &meta)?;
        assert_eq!(tx.capacity(), 48);
        assert_eq!(bus.slot_mut(&tx)?.len(), 48);
        let result = bus.commit_loan(tx, Some(written));
        if written == 48 {
            ok(result)?;
            let RxPoll::Frame(loan) = bus.try_receive_loan(route, ALL)? else {
                return Err("no fixed frame".into());
            };
            assert_eq!(bus.view(&loan)?.map(<[u8]>::len), Some(48));
            ok(bus.return_loan(loan))?;
        } else {
            let error = result.err().ok_or("wrong length admitted")?;
            assert_eq!(error.status(), UCode::InvalidArgument.into());
            assert_eq!(error.exposure(), Exposure::NotExposed);
            assert_eq!(bus.try_receive_loan(route, ALL)?, RxPoll::Empty);
        }
        assert_eq!(bus.free_slots(), 1);
    }
    Ok(())
}

fn assert_all_slots_zeroed(bus: &Bus) {
    assert_eq!(bus.free_slots(), 4);
    assert!(
        bus.verify_free_slots_wiped(),
        "free loopback slots must be wiped without calling reserve_loan"
    );
}

#[test]
fn send_only_routes_reclaim_and_wipe_slots_across_all_cores() -> Outcome {
    const SLOTS: usize = 4;
    let send_only_setup = setup(RouteDirection::SendOnly, 32)?;
    let eight = frame(Some(8), 2)?;
    let absent = frame(None, 2)?;

    // Zero-copy core: commit_loan
    {
        let mut bus = Bus::new(ONE);
        let tx_route = Z::prepare_loan_route(&mut bus, &eight, send_only_setup)?;
        for step in 0..(SLOTS + 4) {
            let tx = Z::reserve_loan(&mut bus, tx_route, &eight)?;
            assert_eq!(bus.free_slots(), SLOTS - 1);
            let fill = 0xA0_u8.wrapping_add(step as u8);
            bus.slot_mut(&tx)?.fill(fill);
            let written = if step % 2 == 0 { 8 } else { 5 };
            ok(Z::commit_loan(&mut bus, tx, Some(written)))?;
            assert_all_slots_zeroed(&bus);
        }
        let tx = Z::reserve_loan(&mut bus, tx_route, &absent)?;
        assert_eq!(bus.free_slots(), SLOTS - 1);
        ok(Z::commit_loan(&mut bus, tx, None))?;
        assert_all_slots_zeroed(&bus);
    }

    // Classic core: send
    {
        let mut bus = Bus::new(ONE);
        let tx_route = UTransportCore::prepare_classic_route(&mut bus, &eight, send_only_setup)?;
        for step in 0..(SLOTS + 4) {
            let payload = [0x50_u8.wrapping_add(step as u8); 8];
            UTransportCore::send(&mut bus, tx_route, &eight, Some(&payload))?;
            assert_all_slots_zeroed(&bus);
        }
        UTransportCore::send(&mut bus, tx_route, &absent, None)?;
        assert_all_slots_zeroed(&bus);
    }

    // Owned core: handoff
    {
        let mut bus = Bus::new(ONE);
        let tx_route = Owned::prepare_owned_route(&mut bus, &eight, send_only_setup)?;
        for step in 0..(SLOTS + 4) {
            let tx = Owned::reserve_owned(&mut bus, tx_route, Some(8))?;
            assert_eq!(bus.free_slots(), SLOTS - 1);
            let payload = [0xC0_u8.wrapping_add(step as u8); 8];
            ok(Owned::handoff(&mut bus, tx, &eight, Some(&payload)))?;
            assert_all_slots_zeroed(&bus);
        }
        let tx = Owned::reserve_owned(&mut bus, tx_route, None)?;
        assert_eq!(bus.free_slots(), SLOTS - 1);
        ok(Owned::handoff(&mut bus, tx, &absent, None))?;
        assert_all_slots_zeroed(&bus);
    }

    Ok(())
}

#[test]
fn send_only_routes_preserve_receive_and_validation_refusals() -> Outcome {
    let mut bus = Bus::new(ONE);
    let four = frame(Some(4), 2)?;
    let wrong_format = frame(Some(4), 3)?;
    let send_only = Z::prepare_loan_route(&mut bus, &four, setup(RouteDirection::SendOnly, 32)?)?;
    let fixed_send_only = Z::prepare_loan_route(
        &mut bus,
        &four,
        setup(RouteDirection::SendOnly, 32)?.with_sizing(PayloadSizing::Fixed),
    )?;

    // Publish one valid frame first to ensure receive refusals hold after SendOnly activity.
    UTransportCore::send(&mut bus, send_only, &four, Some(b"ping"))?;
    assert_all_slots_zeroed(&bus);

    // Receiving on SendOnly returns FailedPrecondition across loan and copy APIs.
    assert_eq!(
        Z::try_receive_loan(&mut bus, send_only, ALL),
        refused(UCode::FailedPrecondition)
    );
    let mut out_meta = frame(None, 0)?;
    let mut out_buf = [0xEE; 8];
    assert_eq!(
        UTransportCore::try_receive_classic(&mut bus, send_only, ALL, &mut out_meta, &mut out_buf),
        refused(UCode::FailedPrecondition)
    );
    assert_eq!(
        Owned::try_receive_owned(&mut bus, send_only, ALL, &mut out_meta, &mut out_buf),
        refused(UCode::FailedPrecondition)
    );
    assert_eq!(
        deliver_copy(&mut bus, send_only, ALL, &mut out_meta, &mut out_buf),
        Err(DeliveryError::Poll(UCode::FailedPrecondition.into()))
    );
    assert_eq!(out_buf, [0xEE; 8]);

    let invalid_commit = Err(CommitRefused::new(
        UCode::InvalidArgument.into(),
        Exposure::NotExposed,
    )
    .ok_or("zero refusal")?);

    // Invalid written length on SendOnly fails with InvalidArgument and wipes/reclaims the slot.
    let tx = Z::reserve_loan(&mut bus, send_only, &four)?;
    bus.slot_mut(&tx)?.copy_from_slice(b"leak");
    assert_eq!(Z::commit_loan(&mut bus, tx, Some(5)), invalid_commit);
    assert_all_slots_zeroed(&bus);

    let tx = Z::reserve_loan(&mut bus, fixed_send_only, &four)?;
    bus.slot_mut(&tx)?.copy_from_slice(b"leak");
    assert_eq!(Z::commit_loan(&mut bus, tx, Some(3)), invalid_commit);
    assert_all_slots_zeroed(&bus);

    // Missing metadata (owned reservation committed via zero-copy) fails and wipes/reclaims.
    let tx = Owned::reserve_owned(&mut bus, send_only, Some(4))?;
    bus.slot_mut(&tx)?.copy_from_slice(b"leak");
    assert_eq!(Z::commit_loan(&mut bus, tx, Some(4)), invalid_commit);
    assert_all_slots_zeroed(&bus);

    let invalid_settled = Err(SettledCommitError::new(
        UCode::InvalidArgument.into(),
        Exposure::NotExposed,
    )
    .ok_or("zero refusal")?);

    // Invalid length and mismatched format on classic send fail with InvalidArgument.
    assert_eq!(
        UTransportCore::send(&mut bus, send_only, &four, Some(b"123")),
        invalid_settled
    );
    assert_eq!(
        UTransportCore::send(&mut bus, send_only, &wrong_format, Some(b"abcd")),
        invalid_settled
    );
    assert_eq!(bus.free_slots(), 4);

    // Mismatched format on zero-copy reserve and owned handoff fail with InvalidArgument.
    assert_eq!(
        Z::reserve_loan(&mut bus, send_only, &wrong_format),
        refused(UCode::InvalidArgument)
    );
    let tx = Owned::reserve_owned(&mut bus, send_only, Some(4))?;
    bus.slot_mut(&tx)?.copy_from_slice(b"leak");
    let refusal = Owned::handoff(&mut bus, tx, &wrong_format, Some(b"abcd"))
        .err()
        .ok_or("mismatched format accepted")?;
    assert_eq!(refusal.status(), UCode::InvalidArgument.into());
    assert_eq!(refusal.exposure(), Exposure::NotExposed);
    let tx = refusal.into_reservation().ok_or("lost reservation")?;
    let refusal = Owned::handoff(&mut bus, tx, &frame(Some(5), 2)?, Some(b"12345"))
        .err()
        .ok_or("oversize handoff accepted")?;
    assert_eq!(refusal.status(), UCode::InvalidArgument.into());
    assert_eq!(refusal.exposure(), Exposure::NotExposed);
    ok(Owned::abort_owned(
        &mut bus,
        refusal.into_reservation().ok_or("lost")?,
    ))?;
    assert_all_slots_zeroed(&bus);
    Ok(())
}

#[test]
fn empty_consts_and_bind_origin_pristine_lifecycle() -> Outcome {
    use up_core::lease::LeaseTable;
    use up_core::profiles::{CompactBus, EcuBus};
    use up_core::UuidIssuer;

    const _EMPTY_LEASE: LeaseTable<4> = LeaseTable::EMPTY;
    const _EMPTY_FRAME: Frame = Frame::EMPTY;
    const _EMPTY_ISSUER: UuidIssuer = UuidIssuer::EMPTY;
    const _EMPTY_BUS_1: CompactBus<1, 8> = CompactBus::<1, 8>::EMPTY;
    const _EMPTY_BUS_2: CompactBus<2, 8> = CompactBus::<2, 8>::EMPTY;
    const _EMPTY_BUS_4: EcuBus<4, 32> = EcuBus::<4, 32>::EMPTY;
    const _EMPTY_BUS_8: CompactBus<8, 8> = CompactBus::<8, 8>::EMPTY;

    let mut table = LeaseTable::<2>::EMPTY;
    assert_eq!(table.origin(), TransportOrigin(0));
    assert!(table.is_pristine());
    assert_eq!(table.bind_origin_pristine(TransportOrigin(7)), Ok(()));
    assert_eq!(table.origin(), TransportOrigin(7));
    assert!(!table.is_pristine());
    assert_eq!(
        table.bind_origin_pristine(TransportOrigin(9)),
        refused(UCode::FailedPrecondition)
    );
    assert_eq!(table.origin(), TransportOrigin(7));

    // Using any slot on an origin-0 table permanently retires pristine state.
    let mut used_table = LeaseTable::<2>::EMPTY;
    let dummy_route = RouteHandle::new(TransportOrigin(0), 0, 0);
    let tx = used_table.reserve(dummy_route, 8)?;
    ok(used_table.abort(tx))?;
    assert!(!used_table.is_pristine());
    assert_eq!(
        used_table.bind_origin_pristine(TransportOrigin(3)),
        refused(UCode::FailedPrecondition)
    );

    // Virgin Loopback::EMPTY accepts bind_origin once, then serves traffic cleanly.
    let mut empty_bus = Bus::EMPTY;
    assert_eq!(empty_bus.origin(), TransportOrigin(0));
    assert!(empty_bus.is_pristine());
    assert_eq!(empty_bus.bind_origin(TransportOrigin(42)), Ok(()));
    assert_eq!(empty_bus.origin(), TransportOrigin(42));
    assert!(!empty_bus.is_pristine());
    assert_eq!(
        empty_bus.bind_origin(TransportOrigin(43)),
        refused(UCode::FailedPrecondition)
    );

    let meta = frame(Some(4), 2)?;
    let bidi = setup(RouteDirection::Bidirectional, 32)?;
    let route = UZeroCopyTransportCore::prepare_loan_route(&mut empty_bus, &meta, bidi)?;
    assert_eq!(route.origin(), TransportOrigin(42));
    ok(publish_copy(&mut empty_bus, route, &meta, Some(b"ping")))?;
    let RxPoll::Frame(rx) = UZeroCopyTransportCore::try_receive_loan(&mut empty_bus, route, ALL)?
    else {
        return Err("missing frame on bound empty bus".into());
    };
    assert_eq!(empty_bus.view(&rx)?, Some(&b"ping"[..]));
    assert_eq!(empty_bus.lease_meta(&rx)?, &meta);
    ok(empty_bus.return_loan(rx))?;
    assert_all_slots_zeroed(&empty_bus);

    // Opening and closing a route at origin 0 also retires pristine state.
    let mut used_bus = Loopback::<2, 32, 16, 128>::EMPTY;
    let route0 = UZeroCopyTransportCore::prepare_loan_route(&mut used_bus, &meta, bidi)?;
    UZeroCopyTransportCore::close_route(&mut used_bus, route0)?;
    assert!(!used_bus.is_pristine());
    assert_eq!(
        used_bus.bind_origin(TransportOrigin(5)),
        refused(UCode::FailedPrecondition)
    );
    Ok(())
}

#[test]
fn copy_frame_zeroes_residual_payload_tail_on_short_and_absent_frames() -> Outcome {
    let mut bus = Bus::new(ONE);
    let route = UTransportCore::prepare_classic_route(
        &mut bus,
        &frame(Some(8), 2)?,
        setup(RouteDirection::Bidirectional, 8)?,
    )?;

    // Frame 1: 8-byte secret payload.
    UTransportCore::send(&mut bus, route, &frame(Some(8), 2)?, Some(b"SECRET64"))?;
    // Frame 2: 2-byte short payload.
    UTransportCore::send(&mut bus, route, &frame(Some(2), 2)?, Some(b"ok"))?;
    // Frame 3: absent payload.
    UTransportCore::send(&mut bus, route, &frame(None, 2)?, None)?;

    let mark = UTransportCore::classic_drain_mark(&bus);
    let mut meta = frame(None, 0)?;
    let mut buf = [0xAA; 8];

    assert_eq!(
        UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut buf)?,
        RxCopy::Frame {
            payload_len: Some(8)
        }
    );
    assert_eq!(&buf, b"SECRET64");

    // Frame 2 overwrites prefix and zeroes stale bytes [2..8].
    assert_eq!(
        UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut buf)?,
        RxCopy::Frame {
            payload_len: Some(2)
        }
    );
    assert_eq!(&buf, b"ok\x00\x00\x00\x00\x00\x00");

    // Refill with non-zero bytes, then deliver absent payload -> entire buffer zeroed.
    buf.fill(0xCC);
    assert_eq!(
        UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut buf)?,
        RxCopy::Frame { payload_len: None }
    );
    assert_eq!(buf, [0u8; 8]);
    Ok(())
}

#[test]
fn loopback_clear_all_wipes_active_slots_and_invalidates_tokens() -> Outcome {
    use UZeroCopyTransportCore as Z;
    let mut bus = Bus::new(ONE);
    let meta = frame(Some(8), 1)?;

    let route = Z::prepare_loan_route(&mut bus, &meta, setup(RouteDirection::Bidirectional, 16)?)?;
    // Slot 0: Ready
    ok(publish_copy(&mut bus, route, &meta, Some(b"ready123")))?;
    // Slot 1: Loaned
    ok(publish_copy(&mut bus, route, &meta, Some(b"loaned12")))?;
    let RxPoll::Frame(rx) = Z::try_receive_loan(&mut bus, route, ALL)? else {
        return Err("expected ready frame".into());
    };
    // Slot 2: Reserved (with dirty bytes written)
    let tx = Z::reserve_loan(&mut bus, route, &meta)?;
    bus.slot_mut(&tx)?.copy_from_slice(b"reserved");
    assert_eq!(bus.free_slots(), 1);

    bus.clear_all();
    assert_all_slots_zeroed(&bus);

    // Previously issued route, reservation, and loan are all stale.
    assert_eq!(bus.admission(route), refused(UCode::NotFound));
    assert_eq!(
        Z::commit_loan(&mut bus, tx, Some(8))
            .err()
            .ok_or("stale tx accepted")?
            .into_settled()
            .map_err(|_| "local stale tx must settle")?
            .status(),
        UCode::FailedPrecondition.into()
    );
    assert_eq!(
        Z::return_loan(&mut bus, rx)
            .err()
            .ok_or("stale rx accepted")?
            .into_settled()
            .map_err(|_| "local stale rx must settle")?,
        UCode::FailedPrecondition.into()
    );

    // Bus can be cleanly reused and every reclaimed slot starts all-zero.
    let fresh_route =
        Z::prepare_loan_route(&mut bus, &meta, setup(RouteDirection::Bidirectional, 16)?)?;
    for _ in 0..4 {
        let fresh_tx = Z::reserve_loan(&mut bus, fresh_route, &meta)?;
        assert_eq!(bus.slot_mut(&fresh_tx)?, [0u8; 8]);
        ok(Z::abort_loan(&mut bus, fresh_tx))?;
    }
    Ok(())
}

#[test]
fn delivery_error_uniform_settlement_and_custody_preservation() -> Outcome {
    let poll = DeliveryError::Poll(UCode::Unavailable.into());
    assert_eq!(poll.status(), UCode::Unavailable.into());
    assert!(!poll.has_loan());
    assert_eq!(poll.into_settled(), Ok(UCode::Unavailable.into()));

    let poll_zero = DeliveryError::Poll(UCode::Ok.into());
    assert_eq!(poll_zero.status(), UCode::Internal.into());
    assert_eq!(poll_zero.into_parts(), (UCode::Internal.into(), None));

    let foreign_loan = RxLease::issue(TransportOrigin(2), 0, 7);
    let retained = DeliveryError::Retained(UCode::ResourceExhausted.into(), foreign_loan);
    assert_eq!(retained.status(), UCode::ResourceExhausted.into());
    assert!(retained.has_loan());
    let held = retained
        .into_settled()
        .err()
        .ok_or("Retained must not settle")?;
    let (status, recovered) = held.into_parts();
    assert_eq!(status, UCode::ResourceExhausted.into());
    assert_eq!(recovered, Some(RxLease::issue(TransportOrigin(2), 0, 7)));

    let consumed_ret = DeliveryError::Return(ReturnRefused::consumed(UCode::DataLoss.into()));
    assert!(!consumed_ret.has_loan());
    assert_eq!(consumed_ret.status(), UCode::DataLoss.into());
    assert_eq!(consumed_ret.into_settled(), Ok(UCode::DataLoss.into()));

    let foreign_ret = DeliveryError::Return(ReturnRefused::rejected(
        ONE,
        RxLease::issue(TransportOrigin(2), 1, 9),
    ));
    assert!(foreign_ret.has_loan());
    let still_held = foreign_ret
        .into_settled()
        .err()
        .ok_or("foreign ReturnRefused must not settle")?;
    assert_eq!(
        still_held.into_loan(),
        Some(RxLease::issue(TransportOrigin(2), 1, 9))
    );
    Ok(())
}

#[test]
fn one_pass_take_ready_preserves_fifo_order_and_drain_marks() -> Outcome {
    let mut table = LeaseTable::<4>::new(ONE);
    let r1 = RouteHandle::new(ONE, 0, 0);
    let r2 = RouteHandle::new(ONE, 1, 0);

    let s0 = table.reserve(r1, 8)?;
    let s1 = table.reserve(r2, 8)?;
    let s2 = table.reserve(r1, 8)?;
    let s3 = table.reserve(r1, 8)?;

    // Commit in reverse slot order so the oldest ready frame sits at the tail slot.
    ok(table.commit(s3, 3))?;
    ok(table.commit(s1, 1))?;
    let mark = table.drain_mark();
    ok(table.commit(s2, 2))?;
    ok(table.commit(s0, 4))?;

    let first = table.take_ready(r1, mark).ok_or("expected slot 3")?;
    assert_eq!(first.slot(), 3);
    assert_eq!(table.ready_len(&first)?, 3);
    assert!(table.take_ready(r1, mark).is_none());
    ok(table.release(first))?;

    let second = table.take_ready(r1, ALL).ok_or("expected slot 2")?;
    assert_eq!(second.slot(), 2);
    ok(table.release(second))?;
    let third = table.take_ready(r1, ALL).ok_or("expected slot 0")?;
    assert_eq!(third.slot(), 0);
    ok(table.release(third))?;
    let other = table.take_ready(r2, mark).ok_or("expected slot 1")?;
    assert_eq!(other.slot(), 1);
    ok(table.release(other))?;
    assert_eq!(table.free_slots(), 4);
    Ok(())
}
