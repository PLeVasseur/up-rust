// SPDX-License-Identifier: Apache-2.0
//! Tests for scoped `profiles::*`, collision-free `prelude`, `HeaderProfile` /
//! `WidensTo` 21-pair lattice, `MAX_*_BYTES` const-asserts, credential-length-redacted
//! `BudgetExceeded`, `FrameMetaRef`, `FrameMeta::init_validated`, `RoutePort`,
//! `UZeroCopyRefSubmit`, and `LoanReader` / `LoanTransform` capacity erasure.

use core::error::Error;
use core::mem::size_of;
use up_core::platform::TargetProfile;
use up_core::prelude::*;
use up_core::profiles::{
    compact, ecu, large_token, narrow, standard, traced, Compact, Custom, Ecu, LargeTokenProfile,
    Narrow, Standard, Traced,
};

// Verify all 6 `prelude::*` + `profiles::<p>::*` glob combinations compile with zero collisions.
macro_rules! check_profile_glob {
    ($mod_test:ident, $profile_mod:ident, $tok:expr, $trc:expr, $safe:expr) => {
        mod $mod_test {
            use core::mem::size_of;
            use up_core::prelude::*;
            use up_core::profiles::$profile_mod::*;

            const _: () = {
                assert!(TOKEN_CAP == $tok);
                assert!(TRACE_CAP == $trc);
                assert!(Profile::TOKEN_CAP == $tok);
                assert!(Profile::TRACE_CAP == $trc);
                assert!(Profile::STACK_SAFE_BY_VALUE == $safe);
                assert!(Attributes::MAX_ATTRIBUTES_BYTES == Profile::MAX_ATTRIBUTES_BYTES);
                assert!(FrameMeta::MAX_FRAME_META_BYTES == Profile::MAX_FRAME_META_BYTES);
                assert!(size_of::<Attributes>() <= Profile::MAX_ATTRIBUTES_BYTES);
                assert!(size_of::<FrameMeta>() <= Profile::MAX_FRAME_META_BYTES);
                assert!(size_of::<TokenBuf>() <= $tok + 8);
                assert!(size_of::<TraceParent>() <= $trc + 8);
            };

            pub(super) fn smoke() {
                let mut attrs = Attributes::empty_raw();
                let mut frame = FrameMeta::empty_raw();
                Profile::clear_attributes(&mut attrs);
                Profile::clear_frame(&mut frame);
                let _ = Profile::as_attributes_ref(&attrs);
                let _ = Profile::as_frame_ref(&frame);
                let bus = Loopback::<1, 16>::new(TransportOrigin(1));
                assert_eq!(bus.free_slots(), 1);
                let _: fn(EthernetLoopback<1>) -> Loopback<1, 1500> = |b| b;
            }
        }
    };
}

check_profile_glob!(glob_compact, compact, 0, 0, true);
check_profile_glob!(glob_traced, traced, 0, 55, true);
check_profile_glob!(glob_narrow, narrow, 256, 128, false);
check_profile_glob!(glob_ecu, ecu, 512, 128, false);
check_profile_glob!(glob_standard, standard, 2048, 128, false);
check_profile_glob!(glob_large_token, large_token, 4096, 128, false);

// Const-assert exact size budgets for capacity-erased & redacted types.
const _: () = {
    assert!(size_of::<FrameMetaRef<'static>>() <= 128);
    assert!(size_of::<HeaderTextField>() == 1);
    assert!(size_of::<BudgetExceeded>() == 8);
    assert!(size_of::<Compact>() == 0);
    assert!(size_of::<Traced>() == 0);
    assert!(size_of::<Narrow>() == 0);
    assert!(size_of::<Ecu>() == 0);
    assert!(size_of::<Standard>() == 0);
    assert!(size_of::<LargeTokenProfile>() == 0);
    assert!(size_of::<Custom<16, 64>>() == 0);
};

// Const-eval check of free `capacity_profile<P>()`.
const ECU_CAP: Option<up_core::platform::CapacityProfile> =
    capacity_profile::<Ecu>(4, 256, 8, 8, 4096);
const _: () = {
    assert!(ECU_CAP.is_some());
};

#[test]
fn all_six_profile_globs_and_capacity_profile_bridge() {
    glob_compact::smoke();
    glob_traced::smoke();
    glob_narrow::smoke();
    glob_ecu::smoke();
    glob_standard::smoke();
    glob_large_token::smoke();

    let cap = ECU_CAP.expect("ecu fits u32");
    assert_eq!(cap.token, 512);
    assert_eq!(cap.trace, 128);
    assert_eq!(cap.slots, 4);
    assert_eq!(cap.slot_bytes, 256);
    assert_eq!(cap.stack_bytes, 4096);
    assert!(cap.fits_on(TargetProfile::HOST));

    #[cfg(target_pointer_width = "64")]
    {
        assert!(capacity_profile::<Custom<{ usize::MAX }, 0>>(1, 8, 0, 0, 4096).is_none());
        assert!(capacity_profile::<Custom<0, { usize::MAX }>>(1, 8, 0, 0, 4096).is_none());
    }
}

#[test]
fn all_21_widening_pairs_compile_and_preserve_fields() -> Result<(), Box<dyn Error>> {
    let topic: UUri = "/10AB/1/1/8001".parse()?;
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    let mut hdr = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
    hdr.encoding = Some(EncodingId(1));

    let mut c_f = compact::FrameMeta::empty_raw();
    let mut t_f = traced::FrameMeta::empty_raw();
    let mut n_f = narrow::FrameMeta::empty_raw();
    let mut e_f = ecu::FrameMeta::empty_raw();
    let mut s_f = standard::FrameMeta::empty_raw();
    let mut l_f = large_token::FrameMeta::empty_raw();

    let mref = FrameMetaRef::for_len(&hdr, Some(4), WireFormatId(7))?;
    c_f.copy_from_meta_ref(&mref)?;

    // Compile-time check all 21 WidensTo pairs via trait helper AND inherent `widen_from`:
    fn check_pair<Src, Dst>()
    where
        Src: HeaderProfile + WidensTo<Dst>,
        Dst: HeaderProfile,
    {
        let _: fn(&Src::Attributes, &mut Dst::Attributes) = widen_attributes_into::<Src, Dst>;
        let _: fn(&Src::FrameMeta, &mut Dst::FrameMeta) = widen_frame_into::<Src, Dst>;
    }

    // 6 from Compact
    check_pair::<Compact, Compact>();
    check_pair::<Compact, Traced>();
    check_pair::<Compact, Narrow>();
    check_pair::<Compact, Ecu>();
    check_pair::<Compact, Standard>();
    check_pair::<Compact, LargeTokenProfile>();
    // 5 from Traced
    check_pair::<Traced, Traced>();
    check_pair::<Traced, Narrow>();
    check_pair::<Traced, Ecu>();
    check_pair::<Traced, Standard>();
    check_pair::<Traced, LargeTokenProfile>();
    // 4 from Narrow
    check_pair::<Narrow, Narrow>();
    check_pair::<Narrow, Ecu>();
    check_pair::<Narrow, Standard>();
    check_pair::<Narrow, LargeTokenProfile>();
    // 3 from Ecu
    check_pair::<Ecu, Ecu>();
    check_pair::<Ecu, Standard>();
    check_pair::<Ecu, LargeTokenProfile>();
    // 2 from Standard
    check_pair::<Standard, Standard>();
    check_pair::<Standard, LargeTokenProfile>();
    // 1 from LargeTokenProfile
    check_pair::<LargeTokenProfile, LargeTokenProfile>();

    // Runtime chain across all 6 profiles: Compact -> Traced -> Narrow -> Ecu -> Standard -> LargeToken
    widen_frame_into::<Compact, Traced>(&c_f, &mut t_f);
    n_f.widen_from(&t_f);
    widen_frame_into::<Narrow, Ecu>(&n_f, &mut e_f);
    s_f.widen_from(&e_f);
    l_f.widen_from(&s_f);
    assert_eq!(l_f, mref);
    assert_eq!(*l_f.attributes(), hdr);
    assert_eq!(FrameMetaRef::from(&l_f), mref);

    // Also exercise UAttributes::widen_from directly:
    let mut std_attrs = standard::Attributes::empty_raw();
    std_attrs.widen_from(e_f.attributes());
    assert_eq!(std_attrs, hdr);
    Ok(())
}

#[test]
fn budget_exceeded_and_frame_meta_ref_redact_token_bytes_and_length() -> Result<(), Box<dyn Error>>
{
    let reply: UUri = "/BB/1/1/0".parse()?;
    let method: UUri = "/AA/1/1/7".parse()?;
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    let base = UAttributesRef::request(
        id,
        ReplyAddress::new(&reply)?,
        MethodAddress::new(&method)?,
        500,
    )?
    .with_encoding(EncodingId(1));

    let secret_short = [b'S'; 513];
    let secret_long = [b'X'; 1777];

    let mut dst_ecu = ecu::FrameMeta::empty_raw();
    let m_short = FrameMetaRef::for_len(
        &base.clone().with_token(&secret_short),
        Some(4),
        WireFormatId(1),
    )?;
    let m_long = FrameMetaRef::for_len(
        &base.clone().with_token(&secret_long),
        Some(4),
        WireFormatId(1),
    )?;

    let err_short = dst_ecu.copy_from_meta_ref(&m_short).expect_err("513 > 512");
    let err_long = dst_ecu.copy_from_meta_ref(&m_long).expect_err("1777 > 512");

    assert_eq!(
        err_short,
        BudgetExceeded {
            field: HeaderTextField::Token,
            capacity: 512
        }
    );
    assert_eq!(err_short, err_long);
    assert_eq!(
        err_short.to_status_code(),
        UStatusCode::from_code(UCode::ResourceExhausted)
    );
    assert_eq!(
        err_short.to_attributes_error(),
        UAttributesError::TokenTooLong
    );

    // Neither Debug nor Display reveals token bytes OR token length.
    let dbg_short = format!("{err_short:?}");
    let dbg_long = format!("{err_long:?}");
    let disp_short = format!("{err_short}");
    let disp_long = format!("{err_long}");
    assert_eq!(dbg_short, dbg_long);
    assert_eq!(disp_short, disp_long);
    assert_eq!(disp_short, "token exceeds profile capacity of 512 bytes");
    for s in [&dbg_short, &disp_short] {
        assert!(
            !s.contains("513") && !s.contains("1777") && !s.contains("SSS") && !s.contains("XXX")
        );
    }

    // FrameMetaRef Debug hides both token bytes and token length identically across lengths.
    let fref_dbg_short = format!("{m_short:?}");
    let fref_dbg_long = format!("{m_long:?}");
    assert_eq!(fref_dbg_short, fref_dbg_long);
    assert!(fref_dbg_short.contains("token: Some(<redacted>)"));
    assert!(!fref_dbg_short.contains("513") && !fref_dbg_short.contains("1777"));

    // TraceParent overflow reports TraceParent + capacity 55.
    let long_trace = b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-ext";
    let mut dst_traced = traced::FrameMeta::empty_raw();
    let m_trace = FrameMetaRef::for_len(
        &base.clone().with_traceparent(long_trace),
        Some(4),
        WireFormatId(1),
    )?;
    let err_trace = dst_traced
        .copy_from_meta_ref(&m_trace)
        .expect_err("58 > 55");
    assert_eq!(
        err_trace,
        BudgetExceeded {
            field: HeaderTextField::TraceParent,
            capacity: 55
        }
    );
    assert_eq!(
        err_trace.to_attributes_error(),
        UAttributesError::TraceParentTooLong
    );
    assert_eq!(
        err_trace.to_string(),
        "traceparent exceeds profile capacity of 55 bytes"
    );

    // Destination stays completely untouched on refusal.
    assert_eq!(dst_ecu.payload_len(), None);
    assert_eq!(dst_traced.payload_len(), None);

    // Runtime narrowing succeeds when active token fits.
    let mut std_src = standard::FrameMeta::empty_raw();
    let fitting_ref =
        FrameMetaRef::for_len(&base.clone().with_token(b"fit"), Some(4), WireFormatId(2))?;
    std_src.copy_from_meta_ref(&fitting_ref)?;
    dst_ecu.copy_from_profile(&std_src)?;
    assert_eq!(dst_ecu, fitting_ref);
    assert_eq!(dst_ecu.attributes().token(), Some(&b"fit"[..]));
    Ok(())
}

/// Capacity-agnostic reader (`0` const generics) reused across Compact, Ecu, and Standard buses.
struct CountingReader {
    frames: u32,
    total_bytes: u32,
    saw_token: bool,
}

impl LoanReader for CountingReader {
    fn read(&mut self, meta: &FrameMetaRef<'_>, bytes: Option<&[u8]>) -> Result<(), UStatusCode> {
        self.frames = self.frames.wrapping_add(1);
        self.total_bytes = self
            .total_bytes
            .wrapping_add(meta.payload_len().unwrap_or(0));
        self.saw_token |= meta.attributes().token.is_some();
        let _ = bytes;
        Ok(())
    }
}

/// Capacity-agnostic transform (`0` const generics) reused across heterogeneous profiles.
struct InvertPayload;

impl LoanTransform for InvertPayload {
    fn apply(
        &mut self,
        _rx_meta: &FrameMetaRef<'_>,
        input: Option<&[u8]>,
        output: &mut [u8],
    ) -> Result<u32, UStatusCode> {
        let Some(src) = input else {
            return Ok(0);
        };
        let mut cur = SlotCursor::new();
        for &b in src {
            cur.put_u8(output, !b)?;
        }
        cur.finish()
    }
}

#[test]
fn loan_erasure_reuses_one_reader_and_transform_and_bridges_cross_profile(
) -> Result<(), Box<dyn Error>> {
    let topic: UUri = "/10AB/1/1/8001".parse()?;
    let reply: UUri = "/BB/1/1/0".parse()?;
    let method: UUri = "/AA/1/1/7".parse()?;
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);

    let pub_hdr =
        UAttributesRef::publish(id, TopicAddress::new(&topic)?)?.with_encoding(EncodingId(1));
    let pub_meta = FrameMetaRef::describe(&pub_hdr, Some(b"ping"), WireFormatId(1))?;

    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    )?;

    let mut compact_bus = compact::Loopback::<2, 32>::new(TransportOrigin(1));
    let mut ecu_bus = ecu::Loopback::<2, 32>::new(TransportOrigin(2));
    let mut std_bus = standard::Loopback::<2, 32>::new(TransportOrigin(3));

    let c_rt = compact_bus.prepare_loan_route_ref(&pub_meta, setup)?;
    let e_rt = ecu_bus.prepare_loan_route_ref(&pub_meta, setup)?;

    // Publish via FrameMetaRef (no owned FrameMeta allocated on caller stack).
    publish_ref_with(&mut compact_bus, c_rt, &pub_meta, &mut SliceWriter(b"ping"))
        .map_err(|e| e.status().to_string())?;

    // Cross-profile zero-copy forwarder using capacity-erased LoanReader + UZeroCopyRefSubmit:
    struct Forward<'a, B> {
        dst: &'a mut B,
        route: RouteHandle,
    }
    impl<B: UZeroCopyTransportCore<512, 128> + UZeroCopyRefSubmit> LoanReader for Forward<'_, B> {
        fn read(
            &mut self,
            meta: &FrameMetaRef<'_>,
            bytes: Option<&[u8]>,
        ) -> Result<(), UStatusCode> {
            publish_ref_with(
                self.dst,
                self.route,
                meta,
                &mut SliceWriter(bytes.unwrap_or(&[])),
            )
            .map_err(|e| e.status())
        }
    }

    let c_mark = compact_bus.loan_drain_mark();
    let mut fwd = Forward {
        dst: &mut ecu_bus,
        route: e_rt,
    };
    assert_eq!(
        receive_with(&mut compact_bus, c_rt, c_mark, &mut fwd).map_err(|e| e.to_string())?,
        ReceiveOutcome::Frame
    );

    // Same capacity-erased CountingReader reads from ECU bus AND Standard bus.
    let mut reader = CountingReader {
        frames: 0,
        total_bytes: 0,
        saw_token: false,
    };
    let e_mark = ecu_bus.loan_drain_mark();
    assert_eq!(
        receive_with(&mut ecu_bus, e_rt, e_mark, &mut reader).map_err(|e| e.to_string())?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        (reader.frames, reader.total_bytes, reader.saw_token),
        (1, 4, false)
    );

    // Standard request with 600 B token: fits StandardBus, refused with ResourceExhausted on EcuBus
    // before reserving or mutating any slot.
    let big_token = [b'T'; 600];
    let req_hdr = UAttributesRef::request(
        id,
        ReplyAddress::new(&reply)?,
        MethodAddress::new(&method)?,
        500,
    )?
    .with_encoding(EncodingId(1))
    .with_token(&big_token);
    let req_meta = FrameMetaRef::describe(&req_hdr, Some(b"ok"), WireFormatId(2))?;

    let s_rt = std_bus.prepare_loan_route_ref(&req_meta, setup)?;
    let e_req_rt = ecu_bus.prepare_loan_route_ref(&req_meta, setup)?;

    assert_eq!(
        ecu_bus.reserve_loan_ref(e_req_rt, &req_meta),
        Err(UCode::ResourceExhausted.into())
    );
    assert_eq!(ecu_bus.free_slots(), 2);

    publish_ref_with(&mut std_bus, s_rt, &req_meta, &mut SliceWriter(b"ok"))
        .map_err(|e| e.status().to_string())?;

    // Capacity-erased LoanTransform runs on StandardBus without <2048, 128>.
    let s_mark = std_bus.loan_drain_mark();
    let RxPoll::Frame(rx) = std_bus.try_receive_loan(s_rt, s_mark)? else {
        return Err("missing standard frame".into());
    };
    let tx = std_bus.reserve_loan_ref(s_rt, &req_meta)?;
    let mut xform = InvertPayload;
    assert_eq!(
        transform_with(&mut std_bus, rx, tx, true, &mut xform).map_err(|e| e.to_string())?,
        2
    );

    let s_mark2 = std_bus.loan_drain_mark();
    assert_eq!(
        receive_with(&mut std_bus, s_rt, s_mark2, &mut reader).map_err(|e| e.to_string())?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        (reader.frames, reader.total_bytes, reader.saw_token),
        (2, 6, true)
    );
    Ok(())
}

#[test]
fn init_validated_and_route_port_round_trip() -> Result<(), Box<dyn Error>> {
    let topic: UUri = "/10AB/1/1/8001".parse()?;
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0005);
    let hdr = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?.with_encoding(EncodingId(2));

    let mut frame = ecu::FrameMeta::empty_raw();
    frame.init_validated(&hdr, Some(4), WireFormatId(3))?;
    assert_eq!(frame.payload_len(), Some(4));
    assert_eq!(frame.wire_format(), WireFormatId(3));

    // Refused init_validated keeps prior frame contents untouched.
    let bad = UAttributesRef {
        id: Some(UUID::from_words(0x16000, 0x8000_0000_0000_0001)),
        ..hdr
    };
    assert_eq!(
        frame.init_validated(&bad, Some(2), WireFormatId(9)),
        Err(UCode::InvalidArgument.into())
    );
    assert_eq!(frame.payload_len(), Some(4));
    assert_eq!(frame.wire_format(), WireFormatId(3));

    // RoutePort binds (bus, route) and serves owned, ref, and erased receive operations.
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        32,
    )?;
    let mut bus = ecu::Loopback::<2, 32>::new(TransportOrigin(6));
    let mref = FrameMetaRef::from(&frame);
    let route = bus.prepare_loan_route_ref(&mref, setup)?;

    let mut port = RoutePort::new(&mut bus, route);
    assert_eq!(port.route(), route);
    port.publish_ref_with(&mref, &mut SliceWriter(b"ab12"))
        .map_err(|e| e.to_string())?;
    port.publish_with(&frame, &mut SliceWriter(b"cd34"))
        .map_err(|e| e.to_string())?;

    let mut reader = CountingReader {
        frames: 0,
        total_bytes: 0,
        saw_token: false,
    };
    let mark = port.drain_mark();
    assert_eq!(
        port.receive_with(mark, &mut reader)
            .map_err(|e| e.to_string())?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        port.receive_with(mark, &mut reader)
            .map_err(|e| e.to_string())?,
        ReceiveOutcome::Frame
    );
    assert_eq!(
        port.receive_with(mark, &mut reader)
            .map_err(|e| e.to_string())?,
        ReceiveOutcome::Empty
    );
    assert_eq!((reader.frames, reader.total_bytes), (2, 8));
    Ok(())
}
