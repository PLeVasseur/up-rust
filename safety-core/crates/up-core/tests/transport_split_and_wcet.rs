// SPDX-License-Identifier: Apache-2.0
//! Integration tests for directional routes, split `UZeroCopyTx`/`UZeroCopyRx`,
//! 1-pass `LeaseTable::take_ready`, and `Loopback::seal` invariant preservation.

use up_core::prelude::*;
use up_core::profiles::{compact, ecu, standard};
use up_core::Loopback;

type Outcome = Result<(), Box<dyn core::error::Error>>;

fn sample_topic() -> Result<UUri, UUriError> {
    UUri::parse(b"/10AB/1/1/8001")
}

fn sample_header(
    seq: u64,
    encoding: Option<EncodingId>,
) -> Result<UAttributesRef<'static>, Box<dyn core::error::Error>> {
    static TOPIC: UUri = UUri::from_packed_fields(
        AuthorityName::empty(),
        EntityId::from_parts(0x10AB, 1),
        1,
        0x8001,
    );
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0000 | seq);
    let mut hdr = UAttributesRef::publish(id, TopicAddress::new(&TOPIC)?)?;
    hdr.encoding = encoding;
    Ok(hdr)
}

struct CaptureReader {
    count: u32,
    last_len: Option<u32>,
    last_first: Option<u8>,
}

impl LoanReader for CaptureReader {
    fn read(&mut self, meta: &FrameMetaRef<'_>, bytes: Option<&[u8]>) -> Result<(), UStatusCode> {
        self.count = self.count.wrapping_add(1);
        self.last_len = meta.payload_len();
        self.last_first = bytes.and_then(|slice| slice.first().copied());
        Ok(())
    }
}

#[test]
fn directional_routes_layout_and_split_semantics() -> Outcome {
    assert_eq!(
        core::mem::size_of::<TxRoute>(),
        core::mem::size_of::<RouteHandle>()
    );
    assert_eq!(
        core::mem::size_of::<RxRoute>(),
        core::mem::size_of::<RouteHandle>()
    );
    assert_eq!(
        core::mem::size_of::<BidiRoute>(),
        core::mem::size_of::<RouteHandle>()
    );
    assert_eq!(core::mem::size_of::<TxRoute>(), 12);

    let raw = RouteHandle::new(TransportOrigin(3), 1, 7);
    let send_only = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::SendOnly,
        8,
        32,
    )?;
    let recv_only = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::ReceiveOnly,
        8,
        32,
    )?;
    let bidi_setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    )?;

    assert_eq!(TxRoute::from_setup(raw, send_only)?.handle(), raw);
    assert_eq!(
        TxRoute::from_setup(raw, recv_only).err(),
        Some(UStatusCode::from_code(UCode::FailedPrecondition))
    );
    assert_eq!(RxRoute::from_setup(raw, recv_only)?.handle(), raw);
    assert_eq!(
        RxRoute::from_setup(raw, send_only).err(),
        Some(UStatusCode::from_code(UCode::FailedPrecondition))
    );
    assert_eq!(
        BidiRoute::from_setup(raw, send_only).err(),
        Some(UStatusCode::from_code(UCode::FailedPrecondition))
    );
    assert_eq!(
        BidiRoute::from_setup(raw, recv_only).err(),
        Some(UStatusCode::from_code(UCode::FailedPrecondition))
    );

    let bidi = BidiRoute::from_setup(raw, bidi_setup)?;
    let (tx, rx) = bidi.split();
    assert_eq!(tx, bidi.tx());
    assert_eq!(rx, bidi.rx());
    assert_eq!(tx.handle(), raw);
    assert_eq!(rx.handle(), raw);
    Ok(())
}

fn sample_routes() -> Result<(RouteSetup, RouteSetup, RouteSetup), UStatusCode> {
    use RouteDirection::{Bidirectional, ReceiveOnly, SendOnly};
    let setup = |direction| RouteSetup::new(AdmissionPath::DirectTrustedSealed, direction, 8, 32);
    Ok((setup(SendOnly)?, setup(ReceiveOnly)?, setup(Bidirectional)?))
}

#[test]
fn prepare_directional_routes_enforces_setup_direction() -> Outcome {
    let hdr = sample_header(1, Some(EncodingId(1)))?;
    let meta = FrameMetaRef::for_len(&hdr, Some(8), WireFormatId(1))?;
    let (send_only, recv_only, bidi_setup) = sample_routes()?;

    let mut bus = ecu::Loopback::<4, 32>::new(TransportOrigin(4));
    assert_eq!(
        prepare_tx_route(&mut bus, &meta, recv_only).err(),
        Some(UStatusCode::from_code(UCode::FailedPrecondition))
    );
    assert_eq!(
        prepare_rx_route(&mut bus, &meta, send_only).err(),
        Some(UStatusCode::from_code(UCode::FailedPrecondition))
    );
    assert_eq!(
        prepare_bidi_route(&mut bus, &meta, send_only).err(),
        Some(UStatusCode::from_code(UCode::FailedPrecondition))
    );
    assert_eq!(
        prepare_bidi_route(&mut bus, &meta, recv_only).err(),
        Some(UStatusCode::from_code(UCode::FailedPrecondition))
    );

    let tx_only = prepare_tx_route(&mut bus, &meta, send_only)?;
    let rx_only = prepare_rx_route(&mut bus, &meta, recv_only)?;
    let bidi = prepare_bidi_route(&mut bus, &meta, bidi_setup)?;
    assert_ne!(tx_only.handle().index(), rx_only.handle().index());
    assert_ne!(rx_only.handle().index(), bidi.handle().index());
    Ok(())
}

#[test]
fn prepare_directional_routes_normalizes_refusals() -> Outcome {
    struct RefusingPort(UStatusCode);
    impl UZeroCopyRefSubmit for RefusingPort {
        fn prepare_loan_route_ref(
            &mut self,
            _: &FrameMetaRef<'_>,
            _: RouteSetup,
        ) -> Result<RouteHandle, UStatusCode> {
            Err(self.0)
        }

        fn reserve_loan_ref(
            &mut self,
            _: RouteHandle,
            _: &FrameMetaRef<'_>,
        ) -> Result<TxReservation, UStatusCode> {
            Err(self.0)
        }
    }

    let hdr = sample_header(1, Some(EncodingId(1)))?;
    let meta = FrameMetaRef::for_len(&hdr, Some(8), WireFormatId(1))?;
    let (tx, rx, both) = sample_routes()?;
    for (raw, expected) in [(0, 13), (i32::MIN, i32::MIN), (14, 14)] {
        let mut port = RefusingPort(UStatusCode::from_raw(raw));
        let error = UStatusCode::from_raw(expected);
        assert_eq!(prepare_tx_route(&mut port, &meta, tx), Err(error));
        assert_eq!(prepare_rx_route(&mut port, &meta, rx), Err(error));
        assert_eq!(prepare_tx_route(&mut port, &meta, both), Err(error));
        assert_eq!(prepare_rx_route(&mut port, &meta, both), Err(error));
        assert_eq!(prepare_bidi_route(&mut port, &meta, both), Err(error));
    }
    Ok(())
}

#[test]
fn split_tx_rx_works_across_heterogeneous_profiles_without_const_generics() -> Outcome {
    fn send_one<T: UZeroCopyTx>(
        tx_port: &mut T,
        route: TxRoute,
        meta: &FrameMetaRef<'_>,
        body: &[u8],
    ) -> Result<(), UStatusCode> {
        let mut writer = SliceWriter(body);
        publish_tx_with(tx_port, route, meta, &mut writer).map_err(|e| e.status())
    }

    fn recv_one<R: UZeroCopyRx>(
        rx_port: &mut R,
        route: RxRoute,
        reader: &mut CaptureReader,
    ) -> Result<ReceiveOutcome, UStatusCode> {
        let mark = rx_port.rx_drain_mark();
        receive_rx_with(rx_port, route, mark, reader).map_err(|e| e.return_refused().status())
    }

    let hdr = sample_header(9, Some(EncodingId(1)))?;
    let meta = FrameMetaRef::describe(&hdr, Some(b"hello"), WireFormatId(2))?;
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    )?;

    let mut compact_bus = compact::Loopback::<2, 32>::new(TransportOrigin(1));
    let mut std_bus = standard::Loopback::<2, 32>::new(TransportOrigin(2));
    let (c_tx, c_rx) = prepare_bidi_route(&mut compact_bus, &meta, setup)?.split();
    let (s_tx, s_rx) = prepare_bidi_route(&mut std_bus, &meta, setup)?.split();

    send_one(&mut compact_bus, c_tx, &meta, b"hello")?;
    send_one(&mut std_bus, s_tx, &meta, b"world")?;

    let mut reader = CaptureReader {
        count: 0,
        last_len: None,
        last_first: None,
    };
    assert_eq!(
        recv_one(&mut compact_bus, c_rx, &mut reader)?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        (reader.count, reader.last_len, reader.last_first),
        (1, Some(5), Some(b'h'))
    );
    assert_eq!(
        recv_one(&mut std_bus, s_rx, &mut reader)?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        (reader.count, reader.last_len, reader.last_first),
        (2, Some(5), Some(b'w'))
    );
    assert_eq!(compact_bus.free_slots(), 2);
    assert_eq!(std_bus.free_slots(), 2);
    Ok(())
}

#[test]
fn split_tx_absent_and_empty_payloads_stay_distinct() -> Outcome {
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        16,
    )?;
    let hdr_absent = sample_header(10, None)?;
    let hdr_empty = sample_header(11, Some(EncodingId(1)))?;
    let meta_absent = FrameMetaRef::for_len(&hdr_absent, None, WireFormatId(1))?;
    let meta_empty = FrameMetaRef::for_len(&hdr_empty, Some(0), WireFormatId(1))?;

    let mut bus = Loopback::<4, 16, 0, 0>::new(TransportOrigin(5));
    let (tx, rx) = prepare_bidi_route(&mut bus, &meta_absent, setup)?.split();

    let mut writer_absent = SliceWriter(b"unused");
    publish_tx_with(&mut bus, tx, &meta_absent, &mut writer_absent).map_err(|e| e.status())?;
    let mut writer_empty = SliceWriter(b"");
    publish_tx_with(&mut bus, tx, &meta_empty, &mut writer_empty).map_err(|e| e.status())?;

    let mut reader = CaptureReader {
        count: 0,
        last_len: Some(99),
        last_first: Some(1),
    };
    let mark = bus.rx_drain_mark();
    assert_eq!(
        receive_rx_with(&mut bus, rx, mark, &mut reader)
            .map_err(|e| e.return_refused().status())?,
        ReceiveOutcome::Frame
    );
    assert_eq!((reader.last_len, reader.last_first), (None, None));
    assert_eq!(
        receive_rx_with(&mut bus, rx, mark, &mut reader)
            .map_err(|e| e.return_refused().status())?,
        ReceiveOutcome::Frame
    );
    assert_eq!((reader.last_len, reader.last_first), (Some(0), None));
    Ok(())
}

#[test]
fn lease_table_one_pass_take_ready_preserves_exact_fifo_worst_case_slot() -> Outcome {
    let origin = TransportOrigin(7);
    let route_a = RouteHandle::new(origin, 0, 0);
    let route_b = RouteHandle::new(origin, 1, 0);
    let mut table = LeaseTable::<8>::new(origin);

    // Reserve all 8 slots; commit slot 7 FIRST (worst-case position for oldest_ready),
    // then slots 6, 5, 4, 3, 2, 1, 0 in reverse order, interleaved across routes.
    let mut reservations: [Option<TxReservation>; 8] =
        [None, None, None, None, None, None, None, None];
    for (idx, slot) in reservations.iter_mut().enumerate() {
        let route = if idx % 2 == 0 { route_b } else { route_a };
        *slot = Some(table.reserve(route, 8)?);
    }
    for (idx, slot) in reservations.iter_mut().enumerate().rev() {
        let Some(tx) = slot.take() else {
            return Err("missing reservation".into());
        };
        table.commit(tx, idx as u32).map_err(|e| e.status())?;
    }

    // Drain route_a: must yield slots 7, 5, 3, 1 in exact commit order.
    let mark = table.drain_mark();
    let mut drained_a = [99u32; 4];
    for out in &mut drained_a {
        let Some(rx) = table.take_ready(route_a, mark) else {
            return Err("expected ready slot on route_a".into());
        };
        *out = rx.slot();
        table.release(rx).map_err(|e| e.status())?;
    }
    assert_eq!(drained_a, [7, 5, 3, 1]);
    assert!(table.take_ready(route_a, mark).is_none());

    // Drain route_b: must yield slots 6, 4, 2, 0 in exact commit order.
    let mut drained_b = [99u32; 4];
    for out in &mut drained_b {
        let Some(rx) = table.take_ready(route_b, mark) else {
            return Err("expected ready slot on route_b".into());
        };
        *out = rx.slot();
        table.release(rx).map_err(|e| e.status())?;
    }
    assert_eq!(drained_b, [6, 4, 2, 0]);
    assert!(table.take_ready(route_b, mark).is_none());
    assert_eq!(table.free_slots(), 8);
    Ok(())
}

#[test]
fn loopback_seal_preserves_sizing_and_route_checks_without_second_validation() -> Outcome {
    let topic = sample_topic()?;
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0042);
    let mut hdr = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
    hdr.encoding = Some(EncodingId(1));
    let meta = FrameMetaRef::for_len(&hdr, Some(8), WireFormatId(1))?;

    let fixed = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        16,
    )?
    .with_sizing(PayloadSizing::Fixed);
    let mut bus = ecu::Loopback::<2, 16>::new(TransportOrigin(8));
    let (tx_route, rx_route) = prepare_bidi_route(&mut bus, &meta, fixed)?.split();

    // Short write on Fixed route must still be rejected by seal/record_written and wipe slot.
    let tx = bus.reserve_tx_ref(tx_route, &meta)?;
    write_tx_at(&mut bus, &tx, 0, b"1234")?;
    let Err(err) = bus.commit_tx(tx, Some(4)) else {
        return Err("fixed route must reject short write".into());
    };
    assert_eq!(err.status(), UStatusCode::from_code(UCode::InvalidArgument));
    assert_eq!(bus.free_slots(), 2);

    // Exact write commits cleanly and preserves validated metadata.
    let tx = bus.reserve_tx_ref(tx_route, &meta)?;
    write_tx_at(&mut bus, &tx, 0, b"12345678")?;
    bus.commit_tx(tx, Some(8)).map_err(|e| e.status())?;
    let RxPoll::Frame(rx) = bus.try_receive_rx(rx_route, bus.rx_drain_mark())? else {
        return Err("expected frame".into());
    };
    let rx_meta = bus.rx_meta_ref(&rx)?;
    assert_eq!(rx_meta.payload_len(), Some(8));
    assert!(rx_meta.validate_for_send().is_ok());
    bus.return_rx(rx).map_err(|e| e.status())?;
    assert_eq!(bus.free_slots(), 2);
    Ok(())
}
