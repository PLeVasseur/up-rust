// SPDX-License-Identifier: Apache-2.0
//! Fault telemetry, non-zero status, `?` error lattice across all 12 settled
//! `up-core` error types, `FaultClass`/`is_safe_to_retry()`, canonical `4 B`
//! `FaultCode` DTC, generic `.bss` `FaultRing<E, N>` / `FaultTelemetry<E, N>`
//! (`184 B` full / `192 B` compact), `LoopbackSnapshot`, and `UStatus::Debug`
//! redaction contract tests.
#![allow(clippy::arithmetic_side_effects)]

use core::error::Error;
use core::mem::size_of;
use up_core::attributes::{
    BudgetExceeded, EncodingId, EndpointError, HeaderTextField, SendRefusal, TokenBuf,
    TopicAddress, TraceParentError, TraceRules, UAttributesError, UAttributesRef,
    UAttributesValidationError,
};
use up_core::diag::{
    CompactFaultEntry, CompactFaultRing, CompactFaultTelemetry, FaultCode, FaultCounters,
    FaultEntry, FaultObserver, FaultRing, FaultTelemetry, NoopObserver, DETAIL_SEND_REFUSAL,
    DETAIL_TTL_EXPIRED, DOMAIN_ATTRIBUTES, DOMAIN_BINDING, DOMAIN_ENDPOINT, DOMAIN_HEX,
    DOMAIN_OEM_MAX, DOMAIN_OEM_MIN, DOMAIN_SOMEIP, DOMAIN_SOMEIP_MAX, DOMAIN_STATUS,
    DOMAIN_STREAMER, DOMAIN_SUBSCRIPTION, DOMAIN_TRACE_PARENT, DOMAIN_TRANSPORT, DOMAIN_URI,
    DOMAIN_UUID, DOMAIN_VALIDATION, DOMAIN_WIRE_E2E, DOMAIN_WIRE_NATIVE, DOMAIN_WIRE_PROTOBUF,
    DOMAIN_WIRE_XCDR2, SAT_CAPACITY, SAT_E2E_CORRUPT, SAT_E2E_REPLAY, SAT_EXPOSURE_UNCERTAIN,
    SAT_INTEGRITY, SAT_PROTOCOL_VIOLATION, SAT_SECURITY, SAT_TRANSIENT, SAT_TTL_EXPIRED,
    SAT_UNSUPPORTED,
};
use up_core::frame::{AdmissionPath, RouteDirection, RouteSetup, TransportOrigin, WireFormatId};
use up_core::hex::{self, HexError};
use up_core::loan::{ReceiveFault, WriteFault};
use up_core::loopback::LoopbackSnapshot;
use up_core::profiles::compact::{FrameMeta as CompactFrame, Loopback as CompactBus};
use up_core::status::{FaultClass, NonZeroStatusCode, RefusalCode, UCode, UStatus, UStatusCode};
use up_core::time::MonoMs;
use up_core::transport::{Exposure, RxPoll, SettledCommitError, UZeroCopyTransportCore};
use up_core::uri::{AuthorityName, EntityId, UUri, UUriError};
use up_core::uuid::{SafetyIdRefusal, UuidError, UUID};

// Compile-time size assertions for bare-metal .bss telemetry layout.
const _: () = assert!(size_of::<NonZeroStatusCode>() == 4);
const _: () = assert!(size_of::<FaultClass>() == 1);
const _: () = assert!(size_of::<Option<FaultClass>>() == 1);
const _: () = assert!(size_of::<FaultCode>() == 4);
const _: () = assert!(size_of::<FaultCounters>() == 48);
const _: () = assert!(size_of::<FaultEntry>() == 16);
const _: () = assert!(size_of::<FaultRing<FaultEntry, 8>>() == 136);
const _: () = assert!(size_of::<FaultTelemetry<FaultEntry, 8>>() == 184);
const _: () = assert!(size_of::<CompactFaultEntry>() == 8);
const _: () = assert!(size_of::<CompactFaultRing<16>>() == 144);
const _: () = assert!(size_of::<CompactFaultTelemetry<16>>() == 192);
const _: () = assert!(size_of::<NoopObserver>() == 0);
const _: () = assert!(size_of::<LoopbackSnapshot>() == 24);
const _: () = assert!(size_of::<SettledCommitError>() == 8);

#[test]
fn nonzero_status_and_refusal_constants_cover_all_16_codes() {
    assert_eq!(NonZeroStatusCode::from_raw(0), None);
    assert_eq!(NonZeroStatusCode::from_code(UCode::Ok), None);
    assert_eq!(NonZeroStatusCode::from_status(UStatusCode::OK), None);
    assert_eq!(
        NonZeroStatusCode::from_status_or_internal(UStatusCode::OK),
        NonZeroStatusCode::INTERNAL
    );
    assert_eq!(UStatusCode::OK.to_nonzero(), None);
    assert_eq!(UStatusCode::OK.refusal_code(), None);
    assert_eq!(UStatusCode::OK.fault_class(), None);
    assert_eq!(UStatusCode::OK.fault_code(), FaultCode::NONE);

    let pairs: [(UCode, RefusalCode, NonZeroStatusCode, UStatusCode); 16] = [
        (
            UCode::Cancelled,
            RefusalCode::CANCELLED,
            NonZeroStatusCode::CANCELLED,
            UStatusCode::CANCELLED,
        ),
        (
            UCode::Unknown,
            RefusalCode::UNKNOWN,
            NonZeroStatusCode::UNKNOWN,
            UStatusCode::UNKNOWN,
        ),
        (
            UCode::InvalidArgument,
            RefusalCode::INVALID_ARGUMENT,
            NonZeroStatusCode::INVALID_ARGUMENT,
            UStatusCode::INVALID_ARGUMENT,
        ),
        (
            UCode::DeadlineExceeded,
            RefusalCode::DEADLINE_EXCEEDED,
            NonZeroStatusCode::DEADLINE_EXCEEDED,
            UStatusCode::DEADLINE_EXCEEDED,
        ),
        (
            UCode::NotFound,
            RefusalCode::NOT_FOUND,
            NonZeroStatusCode::NOT_FOUND,
            UStatusCode::NOT_FOUND,
        ),
        (
            UCode::AlreadyExists,
            RefusalCode::ALREADY_EXISTS,
            NonZeroStatusCode::ALREADY_EXISTS,
            UStatusCode::ALREADY_EXISTS,
        ),
        (
            UCode::PermissionDenied,
            RefusalCode::PERMISSION_DENIED,
            NonZeroStatusCode::PERMISSION_DENIED,
            UStatusCode::PERMISSION_DENIED,
        ),
        (
            UCode::ResourceExhausted,
            RefusalCode::RESOURCE_EXHAUSTED,
            NonZeroStatusCode::RESOURCE_EXHAUSTED,
            UStatusCode::RESOURCE_EXHAUSTED,
        ),
        (
            UCode::FailedPrecondition,
            RefusalCode::FAILED_PRECONDITION,
            NonZeroStatusCode::FAILED_PRECONDITION,
            UStatusCode::FAILED_PRECONDITION,
        ),
        (
            UCode::Aborted,
            RefusalCode::ABORTED,
            NonZeroStatusCode::ABORTED,
            UStatusCode::ABORTED,
        ),
        (
            UCode::OutOfRange,
            RefusalCode::OUT_OF_RANGE,
            NonZeroStatusCode::OUT_OF_RANGE,
            UStatusCode::OUT_OF_RANGE,
        ),
        (
            UCode::Unimplemented,
            RefusalCode::UNIMPLEMENTED,
            NonZeroStatusCode::UNIMPLEMENTED,
            UStatusCode::UNIMPLEMENTED,
        ),
        (
            UCode::Internal,
            RefusalCode::INTERNAL,
            NonZeroStatusCode::INTERNAL,
            UStatusCode::INTERNAL,
        ),
        (
            UCode::Unavailable,
            RefusalCode::UNAVAILABLE,
            NonZeroStatusCode::UNAVAILABLE,
            UStatusCode::UNAVAILABLE,
        ),
        (
            UCode::DataLoss,
            RefusalCode::DATA_LOSS,
            NonZeroStatusCode::DATA_LOSS,
            UStatusCode::DATA_LOSS,
        ),
        (
            UCode::Unauthenticated,
            RefusalCode::UNAUTHENTICATED,
            NonZeroStatusCode::UNAUTHENTICATED,
            UStatusCode::UNAUTHENTICATED,
        ),
    ];

    for (code, refusal, nz, status) in pairs {
        assert_eq!(RefusalCode::from_code(code), Some(refusal));
        assert_eq!(NonZeroStatusCode::from_code(code), Some(nz));
        assert_eq!(NonZeroStatusCode::from_refusal(refusal), nz);
        assert_eq!(refusal.to_nonzero(), nz);
        assert_eq!(refusal.to_status_code(), status);
        assert_eq!(UCode::from(refusal), code);
        assert_eq!(UStatusCode::from(refusal), status);
        assert_eq!(NonZeroStatusCode::from(refusal), nz);
        assert_eq!(UStatusCode::from(nz), status);
        assert_eq!(nz.refusal_code(), Some(refusal));
        assert_eq!(nz.canonical_code(), Some(code));
        assert_eq!(status.to_nonzero(), Some(nz));
        assert_eq!(status.refusal_code(), Some(refusal));
        assert_eq!(UStatus::from(refusal).code(), status);
        assert_eq!(UStatus::from(nz).code(), status);
        assert_eq!(UStatus::from(status).code(), status);
        assert_eq!(UStatus::from(code).code(), status);
        let r_err: &dyn Error = &refusal;
        let nz_err: &dyn Error = &nz;
        assert_eq!(r_err.to_string(), code.as_str());
        assert_eq!(nz_err.to_string(), code.as_str());
        assert!(r_err.source().is_none());
        assert!(nz_err.source().is_none());
    }

    // Non-canonical raw numbers preserve exact value and classify as Integrity.
    for raw in [i32::MIN, -17, 42, i32::MAX] {
        let nz = NonZeroStatusCode::from_raw(raw).expect("nonzero raw");
        assert_eq!(nz.raw_code(), raw);
        assert_eq!(nz.canonical_code(), None);
        assert_eq!(nz.refusal_code(), None);
        assert_eq!(nz.fault_class(), FaultClass::Integrity);
        assert!(nz.is_integrity_fault());
        assert!(!nz.is_retryable());
        assert_eq!(nz.to_string(), format!("status {raw}"));
        assert_eq!(nz.fault_code().ucode_raw(), FaultCode::NON_CANONICAL_UCODE);
        assert_eq!(nz.fault_code().u_code(), None);
        assert!(nz.fault_code().is_integrity_fault());
    }
}

#[test]
fn bare_metal_question_mark_lattice_across_all_12_settled_errors() {
    fn all_to_nonzero(case: u8) -> Result<(), NonZeroStatusCode> {
        match case {
            1 => {
                let _ = hex::decode_nibble(b'z')?;
            }
            2 => {
                let _ = UUID::parse_hyphenated(b"short")?;
            }
            3 => {
                Err(SafetyIdRefusal::PeriodExhausted)?;
            }
            4 => {
                let _ = UUri::parse(b"not-a-uri")?;
            }
            5 => {
                let method = UUri::parse(b"/A/1/1/7")?;
                let _ = TopicAddress::new(&method)?;
            }
            6 => {
                TraceRules::KnownPrefix.validate(b"short")?;
            }
            7 => {
                let _ = TokenBuf::<2>::from_bytes(b"too-long")?;
            }
            8 => {
                Err(BudgetExceeded {
                    field: HeaderTextField::Token,
                    capacity: 512,
                })?;
            }
            9 => {
                UAttributesRef::empty().validate(false)?;
            }
            10 => {
                Err(SendRefusal {
                    code: RefusalCode::UNAVAILABLE,
                    cause: 7,
                })?;
            }
            11 => {
                Err(WriteFault::Overclaim {
                    claimed: 10,
                    capacity: 4,
                })?;
            }
            12 => {
                Err(ReceiveFault::Reader(UStatusCode::from_raw(77)))?;
            }
            13 => {
                Err(RefusalCode::ABORTED)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn all_to_status_code(case: u8) -> Result<(), UStatusCode> {
        all_to_nonzero(case)?;
        if case == 100 {
            let _ = hex::decode_nibble(b'z')?;
            let _ = UUID::parse_hyphenated(b"x")?;
            Err(SafetyIdRefusal::PeriodExhausted)?;
            let _ = UUri::parse(b"x")?;
            let topic = UUri::parse(b"/A/1/1/8001")?;
            let _ = TopicAddress::new(&topic)?;
            TraceRules::KnownPrefix.validate(b"x")?;
            let _ = TokenBuf::<1>::from_bytes(b"xx")?;
            Err(BudgetExceeded {
                field: HeaderTextField::TraceParent,
                capacity: 55,
            })?;
            UAttributesRef::empty().validate(false)?;
            Err(SendRefusal {
                code: RefusalCode::INTERNAL,
                cause: 1,
            })?;
            Err(WriteFault::Slot(UStatusCode::UNAVAILABLE))?;
            Err(ReceiveFault::Poll(UStatusCode::UNAVAILABLE))?;
            Err(RefusalCode::DATA_LOSS)?;
        }
        Ok(())
    }

    fn canonical_to_refusal(case: u8) -> Result<(), RefusalCode> {
        match case {
            1 => {
                let _ = hex::decode_nibble(b'z')?;
            }
            2 => {
                let _ = UUID::parse_hyphenated(b"short")?;
            }
            3 => {
                Err(SafetyIdRefusal::PeriodExhausted)?;
            }
            4 => {
                let _ = UUri::parse(b"bad")?;
            }
            5 => {
                Err(EndpointError::NotTopic)?;
            }
            6 => {
                Err(TraceParentError::BadLength)?;
            }
            7 => {
                Err(UAttributesError::TokenTooLong)?;
            }
            8 => {
                Err(BudgetExceeded {
                    field: HeaderTextField::Token,
                    capacity: 256,
                })?;
            }
            9 => {
                Err(UAttributesValidationError::MissingId)?;
            }
            10 => {
                Err(SendRefusal {
                    code: RefusalCode::PERMISSION_DENIED,
                    cause: 9,
                })?;
            }
            _ => {}
        }
        Ok(())
    }

    let expected_nz = [
        (1, NonZeroStatusCode::INVALID_ARGUMENT),
        (2, NonZeroStatusCode::INVALID_ARGUMENT),
        (3, NonZeroStatusCode::RESOURCE_EXHAUSTED),
        (4, NonZeroStatusCode::INVALID_ARGUMENT),
        (5, NonZeroStatusCode::INVALID_ARGUMENT),
        (6, NonZeroStatusCode::INVALID_ARGUMENT),
        (7, NonZeroStatusCode::RESOURCE_EXHAUSTED),
        (8, NonZeroStatusCode::RESOURCE_EXHAUSTED),
        (9, NonZeroStatusCode::INVALID_ARGUMENT),
        (10, NonZeroStatusCode::UNAVAILABLE),
        (11, NonZeroStatusCode::OUT_OF_RANGE),
        (12, NonZeroStatusCode::from_raw(77).expect("77")),
        (13, NonZeroStatusCode::ABORTED),
    ];
    for (case, want) in expected_nz {
        assert_eq!(all_to_nonzero(case), Err(want), "case {case}");
        assert_eq!(all_to_status_code(case), Err(want.as_status_code()));
    }
    assert_eq!(all_to_status_code(100), Err(UStatusCode::INVALID_ARGUMENT));
    for case in 1..=10 {
        assert!(canonical_to_refusal(case).is_err(), "refusal case {case}");
    }
    assert_eq!(
        RefusalCode::from(UuidError::ClockRollback),
        RefusalCode::FAILED_PRECONDITION
    );
    assert_eq!(
        RefusalCode::from(UuidError::StaleRevision),
        RefusalCode::ABORTED
    );
    assert_eq!(
        RefusalCode::from(UuidError::CounterExhausted),
        RefusalCode::RESOURCE_EXHAUSTED
    );
    assert_eq!(
        RefusalCode::from(UuidError::OutOfRange),
        RefusalCode::OUT_OF_RANGE
    );
    assert_eq!(
        RefusalCode::from(SafetyIdRefusal::PeriodExhausted),
        RefusalCode::RESOURCE_EXHAUSTED
    );
    assert_eq!(
        RefusalCode::from(HexError::OutputTooSmall),
        RefusalCode::OUT_OF_RANGE
    );
    assert_eq!(
        RefusalCode::from(HexError::NibbleOutOfRange),
        RefusalCode::INVALID_ARGUMENT
    );
    // WriteFault/ReceiveFault fail closed on raw 0.
    assert_eq!(
        NonZeroStatusCode::from(WriteFault::Writer(UStatusCode::OK)),
        NonZeroStatusCode::INTERNAL
    );
    assert_eq!(
        NonZeroStatusCode::from(ReceiveFault::Access(UStatusCode::OK)),
        NonZeroStatusCode::INTERNAL
    );
}

#[test]
fn settled_commit_error_retry_and_fault_class_guard_uncertain_exposure() {
    for raw in [1..=16, 42..=42, -7..=-7].into_iter().flatten() {
        let code = UStatusCode::from_raw(raw);
        let not_exp = SettledCommitError::new(code, Exposure::NotExposed).expect("nonzero");
        let uncertain = SettledCommitError::new(code, Exposure::Uncertain).expect("nonzero");

        let expected_retry = matches!(raw, 4 | 8 | 10 | 14);
        assert_eq!(not_exp.is_safe_to_retry(), expected_retry, "raw={raw}");
        assert_eq!(not_exp.fault_class(), code.fault_class().expect("class"));
        assert!(!not_exp.fault_code().is_exposure_uncertain());
        assert_eq!(not_exp.fault_code().is_retryable(), expected_retry);
        assert_eq!(not_exp.fault_code().domain(), DOMAIN_TRANSPORT);
        assert_eq!(not_exp.fault_code().detail(), 0x01);

        // Uncertain exposure MUST NEVER be safe to retry and MUST escalate to Integrity.
        assert!(!uncertain.is_safe_to_retry(), "uncertain raw={raw}");
        assert_eq!(uncertain.fault_class(), FaultClass::Integrity);
        let ufc = uncertain.fault_code();
        assert!(ufc.is_exposure_uncertain());
        assert!(ufc.is_integrity_fault());
        assert!(!ufc.is_retryable());
        assert_eq!(ufc.domain(), DOMAIN_TRANSPORT);
        assert_eq!(ufc.detail(), 0x02);
        assert_eq!(ufc.fault_class(), Some(FaultClass::Integrity));
    }
}

#[test]
fn fault_code_packing_uds_dtc_and_domain_registry() {
    let domains = [
        DOMAIN_STATUS,
        DOMAIN_HEX,
        DOMAIN_UUID,
        DOMAIN_URI,
        DOMAIN_ENDPOINT,
        DOMAIN_TRACE_PARENT,
        DOMAIN_ATTRIBUTES,
        DOMAIN_VALIDATION,
        DOMAIN_TRANSPORT,
        DOMAIN_BINDING,
        DOMAIN_WIRE_E2E,
        DOMAIN_WIRE_NATIVE,
        DOMAIN_WIRE_PROTOBUF,
        DOMAIN_WIRE_XCDR2,
        DOMAIN_STREAMER,
        DOMAIN_SUBSCRIPTION,
        DOMAIN_SOMEIP,
        DOMAIN_SOMEIP_MAX,
        DOMAIN_OEM_MIN,
        DOMAIN_OEM_MAX,
    ];
    for (i, &a) in domains.iter().enumerate() {
        for &b in domains.iter().skip(i + 1) {
            assert_ne!(a, b);
        }
    }
    assert_eq!(DOMAIN_SOMEIP, 0x30);
    assert_eq!(DOMAIN_SOMEIP_MAX, 0x35);
    assert_eq!(DOMAIN_OEM_MIN, 0xF0);
    assert_eq!(DOMAIN_OEM_MAX, 0xFF);

    assert_eq!(FaultCode::NONE.to_u32(), 0);
    assert!(FaultCode::NONE.is_empty());
    assert_eq!(FaultCode::NONE.u_code(), None);
    assert_eq!(FaultCode::NONE.fault_class(), None);
    assert_eq!(FaultCode::NONE.as_static_str(), "NONE");

    let fc = UAttributesError::TokenTooLong.fault_code();
    assert_eq!(fc.domain(), DOMAIN_ATTRIBUTES);
    assert_eq!(fc.detail(), 4);
    assert_eq!(fc.u_code(), Some(UCode::ResourceExhausted));
    assert_eq!(fc.fault_class(), Some(FaultClass::Capacity));
    assert!(fc.is_retryable() && fc.is_capacity());
    assert!(!fc.is_integrity_fault() && !fc.is_exposure_uncertain());
    assert_eq!(FaultCode::from_u32(fc.to_u32()), fc);
    assert_eq!(FaultCode::from_le_bytes(fc.to_le_bytes()), fc);
    assert_eq!(FaultCode::from_be_bytes(fc.to_be_bytes()), fc);
    assert_eq!(
        fc.to_uds_dtc(),
        (
            [
                DOMAIN_ATTRIBUTES,
                4,
                UCode::ResourceExhausted.to_i32() as u8
            ],
            FaultCode::FLAG_RETRYABLE | FaultCode::FLAG_CAPACITY
        )
    );
    assert!(!fc.as_static_str().is_empty());

    let sid = SafetyIdRefusal::PeriodExhausted.fault_code();
    assert_eq!(sid.domain(), DOMAIN_UUID);
    assert_eq!(sid.detail(), 10);
    assert_eq!(
        sid.as_static_str(),
        "uuid: safety ID issuer period exhausted"
    );

    let be = BudgetExceeded {
        field: HeaderTextField::Token,
        capacity: 512,
    }
    .fault_code();
    assert_eq!(be.domain(), DOMAIN_ATTRIBUTES);
    assert_eq!(be.detail(), 6);
    assert_eq!(
        be.as_static_str(),
        "attributes: token exceeds profile capacity"
    );

    let ttl = FaultCode::ttl_expired();
    assert_eq!(ttl.domain(), DOMAIN_VALIDATION);
    assert_eq!(ttl.detail(), DETAIL_TTL_EXPIRED);
    assert_eq!(ttl.u_code(), Some(UCode::DeadlineExceeded));
    assert_eq!(ttl.fault_class(), Some(FaultClass::Transient));
    assert_eq!(ttl.as_static_str(), "validation: TTL expired");

    let sr = SendRefusal {
        code: RefusalCode::UNAUTHENTICATED,
        cause: 99,
    }
    .fault_code();
    assert_eq!(sr.domain(), DOMAIN_VALIDATION);
    assert_eq!(sr.detail(), DETAIL_SEND_REFUSAL);
    assert!(sr.is_security());
    assert_eq!(sr.fault_class(), Some(FaultClass::Security));
}

#[test]
fn fault_counters_generic_ring_telemetry_and_observers() {
    assert_eq!(FaultCounters::EMPTY.to_le_bytes(), [0u8; 48]);
    assert_eq!(LoopbackSnapshot::EMPTY.to_le_bytes(), [0u8; 24]);

    let mut counters = FaultCounters::EMPTY;
    counters.record(FaultCode::NONE);
    assert_eq!(counters, FaultCounters::EMPTY);

    let c_trans = RefusalCode::UNAVAILABLE.fault_code();
    let c_cap = UAttributesError::TokenTooLong.fault_code();
    let c_proto = UUriError::InvalidSyntax.fault_code();
    let c_sec = RefusalCode::UNAUTHENTICATED.fault_code();
    let c_unsup = RefusalCode::CANCELLED.fault_code();
    let c_unc =
        SettledCommitError::from_nonzero(NonZeroStatusCode::UNAVAILABLE, Exposure::Uncertain)
            .fault_code();
    let c_ttl = FaultCode::ttl_expired();
    let c_e2e_corrupt =
        FaultCode::for_domain_refusal(DOMAIN_WIRE_E2E, 0x01, RefusalCode::DATA_LOSS);
    let c_e2e_replay = FaultCode::for_domain_refusal(DOMAIN_WIRE_E2E, 0x23, RefusalCode::ABORTED);

    for code in [
        c_trans,
        c_cap,
        c_proto,
        c_sec,
        c_unsup,
        c_unc,
        c_ttl,
        c_e2e_corrupt,
        c_e2e_replay,
    ] {
        counters.record(code);
    }
    assert_eq!(counters.transient(), 3);
    assert_eq!(counters.capacity(), 1);
    assert_eq!(counters.protocol_violation(), 1);
    assert_eq!(counters.security(), 1);
    assert_eq!(counters.unsupported(), 1);
    assert_eq!(counters.integrity(), 2);
    assert_eq!(counters.exposure_uncertain(), 1);
    assert_eq!(counters.ttl_expired(), 1);
    assert_eq!(counters.e2e_corrupt(), 1);
    assert_eq!(counters.e2e_replay(), 1);
    assert_eq!(counters.last_fault, c_e2e_replay);
    assert!(!counters.has_saturated());
    assert_eq!(
        FaultCounters::from_le_bytes(counters.to_le_bytes()),
        counters
    );

    counters.counts = [u32::MAX; FaultCounters::BUCKET_COUNT];
    for code in [
        c_trans,
        c_cap,
        c_proto,
        c_sec,
        c_unsup,
        c_unc,
        c_ttl,
        c_e2e_corrupt,
        c_e2e_replay,
    ] {
        counters.record(code);
    }
    assert_eq!(counters.transient(), u32::MAX);
    assert!(counters.has_saturated());
    let expected_mask = SAT_TRANSIENT
        | SAT_CAPACITY
        | SAT_PROTOCOL_VIOLATION
        | SAT_SECURITY
        | SAT_UNSUPPORTED
        | SAT_INTEGRITY
        | SAT_EXPOSURE_UNCERTAIN
        | SAT_TTL_EXPIRED
        | SAT_E2E_CORRUPT
        | SAT_E2E_REPLAY;
    assert_eq!(counters.saturated_mask, expected_mask);
    counters.clear();
    assert_eq!(counters, FaultCounters::EMPTY);

    // Non-power-of-two generic FaultRing<FaultEntry, 5> wrap-around (zero `%`).
    let mut ring5 = FaultRing::<FaultEntry, 5>::EMPTY;
    for i in 0..12u64 {
        let code = FaultCode::pack(DOMAIN_OEM_MIN, (i + 1) as u8, 3, FaultCode::FLAG_PROTOCOL);
        ring5.record(MonoMs::from_millis(1_000 + i), code, 0x100 + i as u32);
    }
    assert_eq!(ring5.len(), 5);
    assert_eq!(ring5.overwritten(), 7);
    assert_eq!(
        ring5.entry_from_oldest(0).map(|e| e.timestamp),
        Some(MonoMs::from_millis(1_007))
    );
    assert_eq!(
        ring5.entry_from_oldest(4).map(|e| e.timestamp),
        Some(MonoMs::from_millis(1_011))
    );
    assert_eq!(ring5.entry_from_oldest(5), None);
    assert_eq!(
        ring5.entry_from_newest(0).map(|e| e.timestamp),
        Some(MonoMs::from_millis(1_011))
    );
    assert_eq!(
        ring5.entry_from_newest(4).map(|e| e.timestamp),
        Some(MonoMs::from_millis(1_007))
    );
    assert_eq!(ring5.entry_from_newest(5), None);
    let mut out = [FaultEntry::EMPTY; 5];
    assert_eq!(ring5.copy_into(&mut out), 5);
    for (k, entry) in out.iter().enumerate() {
        assert_eq!(entry.timestamp, MonoMs::from_millis(1_007 + k as u64));
        assert_eq!(FaultEntry::from_le_bytes(entry.to_le_bytes()), *entry);
    }

    // Zero-capacity ring is a clean no-op.
    let mut ring0 = FaultRing::<FaultEntry, 0>::EMPTY;
    ring0.record(MonoMs::from_millis(1), c_trans, 1);
    assert!(ring0.is_empty());
    assert_eq!(ring0.entry_from_oldest(0), None);

    // CompactFaultTelemetry<16> wrap-around + Observer dispatch.
    let mut compact = CompactFaultTelemetry::<16>::EMPTY;
    for i in 0..20u64 {
        compact.on_fault(MonoMs::from_millis(5_000 + i), c_proto, 0xDEAD_BEEF);
    }
    assert_eq!(compact.counters.protocol_violation(), 20);
    assert_eq!(compact.ring.len(), 16);
    assert_eq!(compact.ring.overwritten(), 4);
    assert_eq!(compact.ring.last_timestamp(), MonoMs::from_millis(5_019));
    let oldest = compact.ring.entry_from_oldest(0).expect("oldest");
    assert_eq!(oldest.at_lo_ms, 5_004);
    assert_eq!(
        CompactFaultEntry::from_le_bytes(oldest.to_le_bytes()),
        oldest
    );
    let newest = compact.ring.entry_from_newest(0).expect("newest");
    assert_eq!(newest.at_lo_ms, 5_019);
    compact.clear();
    assert_eq!(compact, CompactFaultTelemetry::EMPTY);

    // FaultTelemetry<FaultEntry, 8> + NoopObserver.
    fn emit_faults<O: FaultObserver>(obs: &mut O) {
        obs.on_fault(
            MonoMs::from_millis(10),
            RefusalCode::UNAVAILABLE.fault_code(),
            1,
        );
        obs.on_fault(
            MonoMs::from_millis(20),
            RefusalCode::DATA_LOSS.fault_code(),
            2,
        );
    }
    let mut noop = NoopObserver;
    emit_faults(&mut noop);
    let mut tel = FaultTelemetry::<FaultEntry, 8>::EMPTY;
    emit_faults(&mut tel);
    assert_eq!(tel.counters.transient(), 1);
    assert_eq!(tel.counters.integrity(), 1);
    assert_eq!(tel.ring.len(), 2);
    assert_eq!(tel.ring.entry_from_oldest(0).map(|e| e.source_tag), Some(1));
    assert_eq!(tel.ring.entry_from_newest(0).map(|e| e.source_tag), Some(2));
}

#[test]
fn unequal_length_tokens_produce_identical_telemetry() {
    let short_secret = [b'A'; 17];
    let long_secret = [b'Z'; 53];
    let mut tel_a = FaultTelemetry::<FaultEntry, 8>::EMPTY;
    let mut tel_b = FaultTelemetry::<FaultEntry, 8>::EMPTY;

    let err_a = TokenBuf::<8>::from_bytes(&short_secret).expect_err("too long");
    let err_b = TokenBuf::<8>::from_bytes(&long_secret).expect_err("too long");
    tel_a.record(MonoMs::from_millis(42), err_a.fault_code(), 7);
    tel_b.record(MonoMs::from_millis(42), err_b.fault_code(), 7);

    // Use `assert!` (never `assert_eq!`) so credentials cannot be printed on failure.
    assert!(tel_a == tel_b);
    let dbg_a = format!("{tel_a:?}");
    let dbg_b = format!("{tel_b:?}");
    assert!(dbg_a == dbg_b);
    assert!(!dbg_a.contains("17") && !dbg_a.contains("53"));
}

#[test]
fn ustatus_debug_redacts_raw_detail_bytes_and_keeps_display_code_only() {
    let secret_a: &[&[u8]] = &[b"hunter2-secret-detail", b"\x00\xff\xde\xad"];
    let secret_b: &[&[u8]] = &[b"different-byte-values", b"\x11\x22\x33\x44"];
    let st_a = UStatus::with_details(UStatusCode::PERMISSION_DENIED, Some("denied"), secret_a);
    let st_b = UStatus::with_details(UStatusCode::PERMISSION_DENIED, Some("denied"), secret_b);

    assert_eq!(st_a.to_string(), "PERMISSION_DENIED");

    let dbg_a = format!("{st_a:?}");
    let dbg_a_pretty = format!("{st_a:#?}");
    let dbg_b = format!("{st_b:?}");
    assert!(dbg_a == dbg_b);
    for text in [&dbg_a, &dbg_a_pretty] {
        assert!(text.contains("PERMISSION_DENIED"));
        assert!(text.contains("<21 bytes>") && text.contains("<4 bytes>"));
        assert!(!text.contains("hunter2") && !text.contains("104, 117"));
        assert!(!text.contains("222, 173") && !text.contains("0xde"));
    }

    for raw in [i32::MIN, -7, 42, i32::MAX] {
        let code = UStatusCode::from_raw(raw);
        let st = UStatus::with_details(code, Some("msg"), &[b"raw-secret"]);
        assert_eq!(st.to_string(), format!("status {raw}"));
        let dbg = format!("{st:?}");
        assert!(dbg.contains("<10 bytes>") && !dbg.contains("raw-secret"));
    }
}

#[test]
fn loopback_snapshot_tracks_occupancy_peaks_exhaustion_discards_and_clear_all(
) -> Result<(), Box<dyn Error>> {
    let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
    let topic = UUri::new(
        AuthorityName::empty(),
        EntityId::from_parts(0x10AB, 1),
        1,
        0x8001,
    )?;
    let mut hdr = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
    hdr.encoding = Some(EncodingId(1));
    let frame = CompactFrame::for_len(&hdr, Some(4), WireFormatId(1))?;

    let mut bus = CompactBus::<2, 16>::new(TransportOrigin(1));
    let initial = bus.snapshot();
    assert_eq!(initial.slots_total, 2);
    assert_eq!(initial.slots_free, 2);
    assert_eq!(initial.peak_in_use, 0);
    assert_eq!(initial.open_routes, 0);
    assert_eq!(initial.peak_routes, 0);
    assert_eq!(initial.reserve_exhausted, 0);
    assert_eq!(initial.frames_discarded, 0);

    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        16,
    )?;
    let r1 = bus.prepare_loan_route(&frame, setup)?;
    let _r2 = bus.prepare_loan_route(&frame, setup)?;

    let tx1 = bus.reserve_loan(r1, &frame)?;
    let tx2 = bus.reserve_loan(r1, &frame)?;
    assert_eq!(
        bus.reserve_loan(r1, &frame),
        Err(UStatusCode::RESOURCE_EXHAUSTED)
    );
    let s1 = bus.snapshot();
    assert_eq!(
        (
            s1.slots_free,
            s1.slots_reserved,
            s1.slots_ready,
            s1.slots_loaned,
            s1.peak_in_use,
            s1.open_routes,
            s1.peak_routes,
            s1.reserve_exhausted,
        ),
        (0, 2, 0, 0, 2, 2, 2, 1)
    );

    bus.commit_loan(tx1, Some(4)).map_err(|e| e.to_string())?;
    bus.commit_loan(tx2, Some(4)).map_err(|e| e.to_string())?;
    let RxPoll::Frame(rx1) = bus.try_receive_loan(r1, bus.loan_drain_mark())? else {
        return Err("expected frame".into());
    };
    let s2 = bus.snapshot();
    assert_eq!(
        (
            s2.slots_free,
            s2.slots_reserved,
            s2.slots_ready,
            s2.slots_loaned
        ),
        (0, 0, 1, 1)
    );

    bus.close_route(r1)?;
    bus.return_loan(rx1).map_err(|e| e.to_string())?;
    let s3 = bus.snapshot();
    assert_eq!(
        (
            s3.slots_free,
            s3.open_routes,
            s3.peak_in_use,
            s3.peak_routes,
            s3.reserve_exhausted,
            s3.frames_discarded,
        ),
        (2, 1, 2, 2, 1, 1)
    );
    assert_eq!(LoopbackSnapshot::from_le_bytes(s3.to_le_bytes()), s3);
    assert_eq!(s3.compact_8b(), [2, 0, 0, 0, 2, 2, 1, 0]);

    bus.reset_peaks();
    let s4 = bus.snapshot();
    assert_eq!((s4.peak_in_use, s4.peak_routes), (0, 1));

    // clear_all zeroes peaks, exhaustion, and discard counters as well as routes and slots.
    bus.clear_all();
    let cleared = bus.snapshot();
    assert_eq!(
        (
            cleared.slots_free,
            cleared.open_routes,
            cleared.peak_in_use,
            cleared.peak_routes,
            cleared.reserve_exhausted,
            cleared.frames_discarded,
        ),
        (2, 0, 0, 0, 0, 0)
    );
    Ok(())
}
