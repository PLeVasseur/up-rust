// SPDX-License-Identifier: Apache-2.0
//! What callers may rely on: traits, sizes, custody, redaction and signatures.
//!
//! Most checks here are compile errors, so `cargo test --no-run` finds them. Rust cannot enumerate the
//! public types, so each one is listed by hand.

mod downstream;

use std::convert::Infallible;
use std::error::Error;
use std::fmt::{Debug, Display};
use std::hash::Hash;
use std::sync::Arc;

use downstream::network::NetworkTransport;
use downstream::waiting_loan::WaitingLoanTransport;
use downstream::{RAW, TestCodec, TestResult, block_on, header, id, topic};
use up_rust::transport::spi::{
    FillRefused, ListenerHandle, LoanPort, LoanToken, ReservationPort, ReservationTicket,
    TokenRefused,
};
use up_rust::{
    AdmissionPath, AttributesCodec, AuthToken, BoxFuture, Capability, CommitError, EncodingId,
    Exposure, FillCause, FillError, FilledLoan, ForwardError, ForwardPath, LayoutIdentity,
    LeaseError, ListenerId, LoanAdoptError, LoanRequest, LoanReturnError, LocalAuthority,
    LocalAuthorityError, MessageFilter, MessageFilterError, NoEnvelope, OwnedBudget, OwnedFrame,
    OwnedFrameError, OwnedPayload, OwnedReservation, OwnedRouteConfig, OwnedRouteError,
    OwnedSendError, PayloadSizing, ReadLoan, RefusalCode, RouteBinding, RouteDirection,
    RouteForwardError, RouteHandle, RouteSetup, RouteSpec, Rx, ServiceReport, TokenInputError,
    TransportHandle, TransportId, TransportIdentity, Tx, TypedRoute, TypedWrite, UAttributes,
    UAttributesImportError, UCode, UListener, UMessage, UMessageType, UOwnedTransport, UStatus,
    UStatusCode, UTransport, UTypedZeroCopyTransport, UUri, UZeroCopyByteTransport, UpNativeLayout,
    UuidGenerator, WireCodec, WireDecoder, WireEncoder, WireEnvelope, WireFormatId, WriteLoan,
    ZeroCopyDomain,
};

/// Fails to compile unless each type meets every listed bound.
macro_rules! assert_impl {
    ($($ty:ty),+ $(,)? => $($bound:tt)+) => {
        const _: () = {
            const fn check<T: $($bound)+>() {}
            $(check::<$ty>();)+
        };
    };
}

/// Fails to compile (E0283 or E0790) if the type implements the trait: two blanket impls then apply
/// and `_` is ambiguous.
macro_rules! assert_not_impl {
    ($($ty:ty),+ $(,)? => $bound:path) => {
        $(const _: () = {
            trait Ambiguous<Tag> {
                fn check() {}
            }
            struct Implemented;
            impl<T: ?Sized> Ambiguous<()> for T {}
            impl<T: ?Sized + $bound> Ambiguous<Implemented> for T {}
            let _ = <$ty as Ambiguous<_>>::check;
        };)+
    };
}

/// Fails to compile unless the type is `Copy` and at most 64 bytes long.
macro_rules! assert_small_copy {
    ($($ty:ty),+ $(,)?) => {
        const _: () = {
            const fn check<T: Copy>() {
                assert!(size_of::<T>() <= 64);
            }
            $(check::<$ty>();)+
        };
    };
}

#[derive(Clone, Copy)]
struct OneByteLayout;

impl UpNativeLayout for OneByteLayout {
    const LAYOUT_ID: u32 = 1;
    const SIZE: usize = 1;
    const ALIGN: usize = 1;
    const GENERATION: u32 = 1;
    const LITTLE_ENDIAN: bool = cfg!(target_endian = "little");
    const INITIALIZED: usize = 1;
}

// Shareable values, handles, and settled errors cross threads and can be shared across threads.
assert_impl!(
    AuthToken, TokenInputError, UAttributesImportError, UStatus, UAttributes, UMessage,
    OwnedPayload, OwnedFrame, OwnedReservation<'static>, OwnedBudget, OwnedRouteConfig,
    LocalAuthority, LocalAuthorityError, MessageFilter, TransportId, ListenerId,
    Capability, Exposure, ServiceReport, ZeroCopyDomain, ForwardPath, TransportHandle,
    LoanRequest<'static>, LoanToken, ReservationTicket, UuidGenerator, OwnedFrameError,
    OwnedSendError, CommitError, FillCause<Infallible>, MessageFilterError, OwnedRouteError,
    TokenRefused, FillRefused, LayoutIdentity, RouteBinding,
    TypedRoute<'static, WaitingLoanTransport>, NoEnvelope, RouteSpec<'static>,
    LeaseError<up_rust::up_core::lease::TxReservation>, up_rust::OwnedSendFailure
    => Send + Sync + Debug
);
// Zero-copy loan handles and Tier-1 loan-carrying errors are `Send + !Sync`.
assert_impl!(
    WriteLoan<'static>, FilledLoan<'static>, ReadLoan<'static>,
    FillError<'static, Infallible>, LoanReturnError<'static>, LoanAdoptError<'static>,
    ForwardError<'static>, RouteForwardError<'static>, TypedWrite<'static, OneByteLayout>
    => Send + Debug
);
assert_not_impl!(
    WriteLoan<'static>, FilledLoan<'static>, ReadLoan<'static>,
    FillError<'static, Infallible>, LoanReturnError<'static>, LoanAdoptError<'static>,
    ForwardError<'static>, RouteForwardError<'static>, TypedWrite<'static, OneByteLayout>
    => Sync
);
// Values, guards and all custody errors compare.
assert_impl!(
    AuthToken, TokenInputError, UAttributesImportError, UStatus, UAttributes, UMessage,
    OwnedPayload, OwnedFrame, OwnedBudget, OwnedRouteConfig, LocalAuthority, LocalAuthorityError,
    MessageFilter, TransportId, ListenerId, Capability, Exposure, ServiceReport, ZeroCopyDomain,
    ForwardPath, LoanRequest<'static>, WriteLoan<'static>, FilledLoan<'static>, ReadLoan<'static>,
    LoanToken, ReservationTicket, OwnedFrameError, OwnedSendError, CommitError,
    FillCause<Infallible>, FillError<'static, Infallible>, FillError<'static, UCode>,
    LoanReturnError<'static>, LoanAdoptError<'static>, ForwardError<'static>,
    RouteForwardError<'static>, MessageFilterError, OwnedRouteError, TokenRefused, FillRefused,
    LayoutIdentity, RouteBinding, TypedWrite<'static, OneByteLayout>,
    up_rust::OwnedSendFailure
    => PartialEq + Eq
);
// Names are keys.
assert_impl!(TransportId, ListenerId, ZeroCopyDomain, RouteHandle => Hash + Ord);
assert_impl!(LocalAuthority, LayoutIdentity, TokenInputError, UAttributesImportError => Hash);
// Tier-2 settled errors implement `Display + Error`.
assert_impl!(
    UStatus, OwnedFrameError, CommitError, FillCause<Infallible>,
    up_rust::PayloadConversionError<up_rust::OwnedPayload>, LocalAuthorityError,
    MessageFilterError, OwnedRouteError, FillRefused,
    TokenInputError, UAttributesImportError
    => Display + Error
);
// Tier-1 live custody errors implement `Display` but MUST NOT implement `std::error::Error`.
assert_impl!(
    OwnedSendError, FillError<'static, Infallible>,
    LoanReturnError<'static>, LoanAdoptError<'static>, ForwardError<'static>,
    RouteForwardError<'static>, TokenRefused, up_rust::OwnedSendFailure
    => Display
);
assert_not_impl!(
    OwnedSendError, FillError<'static, Infallible>,
    FillError<'static, UStatus>, LoanReturnError<'static>, LoanAdoptError<'static>,
    ForwardError<'static>, RouteForwardError<'static>, TokenRefused, up_rust::OwnedSendFailure
    => Error
);
assert_impl!(Capability, LocalAuthority => Display);

assert_small_copy!(
    TransportId,
    ListenerId,
    Capability,
    Exposure,
    ServiceReport,
    ZeroCopyDomain,
    ForwardPath,
    OwnedBudget,
    LocalAuthorityError,
    MessageFilterError,
    OwnedRouteError,
    RouteHandle,
    LayoutIdentity,
    TokenInputError,
    UAttributesImportError,
    NoEnvelope,
);
assert_impl!(
    UStatus, UAttributes, UMessage, OwnedRouteConfig, LocalAuthority, MessageFilter,
    TransportHandle, LoanRequest<'static>, CommitError, FillCause<Infallible>, LayoutIdentity,
    TokenInputError, UAttributesImportError
    => Clone
);
assert_not_impl!(
    AuthToken, UStatus, UAttributes, UMessage, OwnedRouteConfig, LocalAuthority, MessageFilter,
    RouteBinding, TypedRoute<'static, WaitingLoanTransport>, TypedWrite<'static, OneByteLayout>
    => Copy
);

// Custody moves. Credentials, guards, tokens, owned frames and mutable state are `!Clone`.
assert_not_impl!(
    AuthToken, OwnedPayload, OwnedFrame, OwnedReservation<'static>, WriteLoan<'static>,
    FilledLoan<'static>, ReadLoan<'static>, LoanToken, ReservationTicket, OwnedFrameError,
    OwnedSendError, FillError<'static, Infallible>, LoanReturnError<'static>,
    LoanAdoptError<'static>, ForwardError<'static>, RouteForwardError<'static>, TokenRefused,
    UuidGenerator, RouteBinding, TypedRoute<'static, WaitingLoanTransport>,
    TypedWrite<'static, OneByteLayout>, LeaseError<up_rust::up_core::lease::TxReservation>
    => Clone
);

// `?` never drops what an error holds, and never drops the exposure of a refused commit.
assert_not_impl!(UStatus => From<OwnedSendError>);
assert_not_impl!(UStatus => From<up_rust::OwnedSendFailure>);
assert_not_impl!(UStatus => From<OwnedFrameError>);
assert_not_impl!(UStatus => From<CommitError>);
assert_not_impl!(UStatus => From<TokenRefused>);
assert_not_impl!(UStatus => From<FillError<'static, Infallible>>);
assert_not_impl!(UStatus => From<LoanReturnError<'static>>);
assert_not_impl!(UStatus => From<LoanAdoptError<'static>>);
assert_not_impl!(UStatus => From<ForwardError<'static>>);
assert_not_impl!(UStatus => From<RouteForwardError<'static>>);
assert_not_impl!(UStatus => From<FillCause<UCode>>);
assert_not_impl!(UStatus => From<FillCause<UStatus>>);

// Bare statuses and refusal codes never silently fabricate an `Exposure`.
assert_not_impl!(CommitError => From<UStatus>);
assert_not_impl!(CommitError => From<UCode>);
assert_not_impl!(CommitError => From<UStatusCode>);
assert_not_impl!(CommitError => From<RefusalCode>);
assert_not_impl!(OwnedSendError => From<UStatus>);
assert_not_impl!(OwnedSendError => From<UCode>);
assert_not_impl!(OwnedSendError => From<UStatusCode>);
assert_not_impl!(OwnedSendError => From<RefusalCode>);
assert_not_impl!(ForwardError<'static> => From<UStatus>);
assert_not_impl!(ForwardError<'static> => From<RefusalCode>);
assert_not_impl!(RouteForwardError<'static> => From<UStatus>);
assert_not_impl!(RouteForwardError<'static> => From<RefusalCode>);
assert_not_impl!(up_rust::OwnedSendFailure => From<UStatus>);
assert_not_impl!(up_rust::OwnedSendFailure => From<RefusalCode>);
assert_not_impl!(LoanAdoptError<'static> => From<UStatus>);
assert_not_impl!(LoanAdoptError<'static> => From<RefusalCode>);

// The capability matrix, for transports offering distinct subsets and up-core v2 traits.
assert_impl!(NetworkTransport => UTransport + UOwnedTransport);
assert_not_impl!(NetworkTransport => UZeroCopyByteTransport);
assert_not_impl!(NetworkTransport => UTypedZeroCopyTransport);
assert_impl!(WaitingLoanTransport => UZeroCopyByteTransport);
assert_not_impl!(WaitingLoanTransport => UTransport);
assert_not_impl!(WaitingLoanTransport => UOwnedTransport);
assert_impl!(TypedRoute<'static, WaitingLoanTransport> => UTypedZeroCopyTransport);
assert_impl!(up_rust::up_core::profiles::compact::Loopback<2, 32> => Tx + Rx);
assert_impl!(NoEnvelope => WireEnvelope);

// The traits are object safe, and a codec is any type that encodes and decodes a header.
assert_impl!(
    Arc<dyn UTransport>, Arc<dyn UOwnedTransport>, Arc<dyn UZeroCopyByteTransport>,
    Arc<dyn TransportIdentity>, Arc<dyn UListener>, Arc<dyn ListenerHandle>,
    Arc<dyn AttributesCodec>, Arc<dyn ReservationPort>, Arc<dyn LoanPort>,
    Arc<dyn WireEncoder<str>>, Arc<dyn WireDecoder<String>>,
    Arc<dyn WireCodec<Message = u32> + Send + Sync>, Arc<dyn WireEnvelope + Send + Sync>
    => Send + Sync
);
assert_impl!(TestCodec => AttributesCodec);
assert_impl!(BoxFuture<'static, ()> => Send);
assert_impl!(up_rust::SendFuture<'static>, up_rust::CommitReceipt<'static> => Send + Unpin + Debug);
assert_not_impl!(up_rust::SendFuture<'static>, up_rust::CommitReceipt<'static>, up_rust::RxLoanPoll<'static> => Clone);
assert_impl!(up_rust::ExposureWitness => Send + Sync + Debug + Clone + Unpin);
assert_impl!(up_rust::HandleSendFuture<'static> => Send + Debug + Unpin);
assert_impl!(up_rust::UninitWriteCursor<'static> => Send + Sync + Unpin + Debug);
assert_impl!(up_rust::RxLoanPoll<'static> => Send + Unpin + Debug);
assert_not_impl!(up_rust::RxLoanPoll<'static> => Sync);
assert_impl!(up_rust::ByteChunk => Send + Sync + Clone + Debug);

const _: fn(&UMessage) -> Result<Option<&[u8]>, UStatus> = UMessage::try_payload;
const _: fn(&UMessage) -> &UAttributes = UMessage::attributes;
const _: fn(&OwnedFrame) -> Result<Option<usize>, UStatus> = OwnedFrame::try_payload_len;
const _: fn(
    WriteLoan<'static>,
    &[u8],
) -> Result<FilledLoan<'static>, FillError<'static, Infallible>> = WriteLoan::write_all;
const _: fn(FilledLoan<'static>) -> Result<up_rust::CommitReceipt<'static>, CommitError> =
    FilledLoan::commit;

/// Compiles only if a loan does not borrow the header that it was requested with.
fn loan_outlives_its_request(
    transport: &WaitingLoanTransport,
    route: RouteHandle,
) -> Result<WriteLoan<'_>, Box<dyn Error>> {
    let header = header(1, false)?;
    let request = LoanRequest::new(route, &header, None)?;
    Ok(block_on(transport.reserve_loan(request))?)
}

/// Results are returned by value along the whole send path, so they stay small.
#[test]
fn values_on_the_send_path_are_small() {
    assert_eq!(size_of::<UAttributes>(), size_of::<usize>());
    assert!(size_of::<UMessage>() <= 64);
    assert!(size_of::<Result<up_rust::CommitReceipt<'_>, OwnedSendError>>() <= 128);
    assert!(size_of::<Result<FilledLoan<'_>, FillError<'_, Infallible>>>() <= 128);
    assert!(size_of::<FillError<'_, OwnedSendError>>() < 128);
    assert!(size_of::<FillError<'_, CommitError>>() < 128);
    assert!(size_of::<Result<FilledLoan<'_>, FillError<'_, [u8; 4096]>>>() <= 128);
    assert!(size_of::<Result<(), LoanReturnError<'_>>>() <= 128);
    assert!(size_of::<Result<ForwardPath, RouteForwardError<'_>>>() <= 128);
}

/// Compares renderings with `assert!`, so a failure does not print the secret.
fn assert_same_debug<T: Debug>(left: &T, right: &T) {
    assert!(format!("{left:?}") == format!("{right:?}"));
    assert!(format!("{left:#?}") == format!("{right:#?}"));
}

#[test]
fn debug_reveals_neither_tokens_nor_payloads_nor_spi_keys() -> TestResult {
    let (tok_a, tok_b) = (
        AuthToken::try_new(b"hunter2!")?,
        AuthToken::try_new(b"Tr0ub4d0_much_longer_secret")?,
    );
    assert!(tok_a != tok_b && !format!("{tok_a:?}{tok_a:#?}").contains("hunter2"));
    assert_same_debug(&tok_a, &tok_b);

    let request = |secret: &str| -> Result<UAttributes, Box<dyn Error>> {
        let header = UAttributes::request(id(1), "/A/1/1/0".parse()?, "/B/1/1/7".parse()?, 1_000)?;
        Ok(header
            .with_token(AuthToken::try_new(secret.as_bytes())?)
            .with_encoding(RAW))
    };
    let (left, right) = (request("hunter2!")?, request("Tr0ub4d0")?);
    assert!(left != right);
    assert_same_debug(&left, &right);
    let route = RouteHandle::new(up_rust::TransportOrigin(1), 0, 0);
    assert_same_debug(
        &LoanRequest::new(route, &left, Some(4))?,
        &LoanRequest::new(route, &right, Some(4))?,
    );
    let (left, right) = (
        UMessage::from_parts(left, Some(b"left".to_vec()))?,
        UMessage::from_parts(right, Some(b"RGHT".to_vec()))?,
    );
    assert_same_debug(&left, &right);
    let (left, right) = (OwnedFrame::from(left), OwnedFrame::from(right));
    assert_same_debug(&left, &right);
    let refused = |frame| OwnedSendError::not_exposed(UStatus::from_code(UCode::Aborted), frame);
    assert_same_debug(&refused(left), &refused(right));
    assert_same_debug(
        &UStatus::with_details(UCode::Aborted, None, vec![b"left".to_vec()]),
        &UStatus::with_details(UCode::Aborted, None, vec![b"RGHT".to_vec()]),
    );

    let (t1, t2) = (
        ReservationTicket::try_issue(Some(4))?,
        ReservationTicket::try_issue(Some(4))?,
    );
    assert_ne!(t1, t2);
    assert_same_debug(&t1, &t2);
    assert_eq!(format!("{t1:?}{t1:#?}").matches("<redacted>").count(), 2);

    let (k1, k2) = (LoanToken::try_issue(0, 0)?, LoanToken::try_issue(0, 0)?);
    let k1_key = k1.key().to_string();
    assert_ne!(k1, k2);
    assert_same_debug(&k1, &k2);
    assert!(!format!("{k1:?}{k1:#?}").contains(&k1_key));
    let mk_refusal = |token| TokenRefused {
        status: UStatus::from_code(UCode::Unavailable),
        token: Some(token),
    };
    let (r1, r2) = (mk_refusal(k1), mk_refusal(k2));
    assert_ne!(r1, r2);
    assert_same_debug(&r1, &r2);
    assert!(!format!("{r1:?}{r1:#?}").contains(&k1_key));
    Ok(())
}

#[test]
fn transport_handle_rejects_foreign_id_and_duplicate_capability() -> TestResult {
    let net = Arc::new(NetworkTransport::new(
        TransportId(10),
        LocalAuthority::unnamed(),
    )?);
    let loan = Arc::new(WaitingLoanTransport::with_capacity(TransportId(10), 2, 64)?);
    let foreign_net = Arc::new(NetworkTransport::new(
        TransportId(11),
        LocalAuthority::unnamed(),
    )?);
    let foreign_loan = Arc::new(WaitingLoanTransport::with_capacity(TransportId(11), 2, 64)?);
    let base = TransportHandle::new(TransportId(10));
    for err in [
        base.clone().with_classic(foreign_net.clone()),
        base.clone().with_owned(foreign_net),
        base.clone().with_zero_copy(foreign_loan),
    ] {
        assert_eq!(downstream::code(err), Some(UCode::InvalidArgument));
    }
    let handle = base
        .with_classic(net.clone())?
        .with_owned(net.clone())?
        .with_zero_copy(loan.clone())?;
    for err in [
        handle.clone().with_classic(net.clone()),
        handle.clone().with_owned(net),
        handle.with_zero_copy(loan),
    ] {
        assert_eq!(downstream::code(err), Some(UCode::AlreadyExists));
    }
    Ok(())
}

#[test]
fn owned_budgets_name_the_limit_that_is_wrong() -> TestResult {
    use up_rust::RouteDirection::{Bidirectional, ReceiveOnly, SendOnly};
    let sender = OwnedBudget::new()
        .with_sender_limit(1)
        .with_work_limit(1)
        .with_max_payload_bytes(8);
    let receiver = OwnedBudget::new()
        .with_receiver_limit(2)
        .with_return_limit(2)
        .with_work_limit(1);
    assert_eq!(sender.validate(SendOnly), Ok(()));
    assert_eq!(receiver.validate(ReceiveOnly), Ok(()));
    for (budget, direction, error) in [
        (
            OwnedBudget::new(),
            SendOnly,
            OwnedRouteError::ZeroSenderLimit,
        ),
        (
            sender.with_sender_backing_bytes(7),
            SendOnly,
            OwnedRouteError::BackingBelowOnePayload,
        ),
        (
            receiver.with_sender_limit(1),
            ReceiveOnly,
            OwnedRouteError::UnusedSenderLimit,
        ),
        (sender, Bidirectional, OwnedRouteError::ZeroReceiverLimit),
        (
            receiver.with_return_limit(1),
            ReceiveOnly,
            OwnedRouteError::ReturnLimitBelowReceiverLimit,
        ),
        (
            sender.with_receiver_limit(1),
            SendOnly,
            OwnedRouteError::UnusedReceiverLimit,
        ),
        (
            receiver.with_work_limit(0),
            ReceiveOnly,
            OwnedRouteError::ZeroWorkLimit,
        ),
    ] {
        assert_eq!(budget.validate(direction), Err(error));
        let config = OwnedRouteConfig::new(direction, &topic()?, None, budget);
        assert_eq!(config.err(), Some(error));
    }
    let method = "/B/1/1/7".parse()?;
    assert_eq!(
        OwnedRouteConfig::new(SendOnly, &method, None, sender),
        Err(OwnedRouteError::Addresses(MessageFilterError::Resources))
    );
    Ok(())
}

#[test]
fn an_encoder_appends_or_leaves_the_output_alone() -> TestResult {
    struct Even;
    impl WireEncoder<u8> for Even {
        fn encode(&self, value: &u8, out: &mut Vec<u8>) -> Result<(), UStatus> {
            if !value.is_multiple_of(2) {
                return Err(UStatus::from_code(UCode::InvalidArgument));
            }
            out.push(*value);
            Ok(())
        }
    }
    let mut out = b"kept".to_vec();
    assert_eq!(
        downstream::code(Even.encode(&1, &mut out)),
        Some(UCode::InvalidArgument)
    );
    assert_eq!(out, b"kept");
    Even.encode(&2, &mut out)?;
    assert_eq!(out, b"kept\x02");
    assert_eq!(
        UMessage::encode(header(1, true)?, &1, &Even),
        Err(UStatus::from_code(UCode::InvalidArgument))
    );
    assert_eq!(
        UMessage::encode(header(1, false)?, &2, &Even),
        Err(UStatus::from(
            up_rust::UAttributesValidationError::MissingEncoding
        ))
    );

    let sent = header(2, true)?;
    let mut bytes = Vec::new();
    TestCodec.encode(&sent, &mut bytes)?;
    assert_eq!(TestCodec.decode(&bytes)?, sent);
    bytes.push(0);
    assert_eq!(
        downstream::code(TestCodec.decode(&bytes)),
        Some(UCode::InvalidArgument)
    );
    Ok(())
}

/// Compiles only if `TypedWrite` outlives the per-frame header reference passed to `loan_uninit`.
fn typed_write_outlives_frame_header<'a, T: UpNativeLayout, B: UTypedZeroCopyTransport>(
    route: &'a B,
) -> Result<TypedWrite<'a, T>, Box<dyn Error>> {
    let per_frame = header(42, true)?;
    Ok(block_on(route.loan_uninit::<T>(&per_frame))?)
}

#[test]
fn typed_zero_copy_signatures_and_binding_match_are_pinned() -> TestResult {
    let _: fn(&RouteBinding) -> RouteHandle = RouteBinding::handle;
    let _: fn(&RouteBinding) -> RouteSetup = RouteBinding::setup;
    let _: fn(&RouteBinding) -> AdmissionPath = RouteBinding::admission;
    let _: fn(&RouteBinding) -> RouteDirection = RouteBinding::direction;
    let _: fn(&RouteBinding) -> PayloadSizing = RouteBinding::sizing;
    let _: fn(&RouteBinding) -> WireFormatId = RouteBinding::format;
    let _: fn(&RouteBinding) -> EncodingId = RouteBinding::encoding;
    let _: fn(&RouteBinding) -> UMessageType = RouteBinding::kind;
    let _: fn(&RouteBinding) -> &UUri = RouteBinding::source;
    let _: fn(&RouteBinding) -> Option<&UUri> = RouteBinding::sink;
    let _: fn(&RouteBinding) -> LayoutIdentity = RouteBinding::layout;
    let _: fn(&RouteBinding, &UAttributes) -> bool = RouteBinding::matches_header;

    let bus = WaitingLoanTransport::with_capacity(TransportId(99), 2, 64)?;
    let src_a = topic()?;
    let src_b: UUri = "//vehicle1/3BA/1/3/9877".parse()?;
    let sink_a: UUri = "//vehicle1/FFFF/FFFF/FF/FFFF".parse()?;
    let template = UAttributes::publish(id(1), src_a.clone())?.with_encoding(RAW);
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        64,
        1,
    )?
    .with_sizing(PayloadSizing::Fixed);
    let handle = bus.prepare_typed_route(
        setup,
        &template,
        WireFormatId(41),
        LayoutIdentity::of::<OneByteLayout>(),
    )?;
    let binding = RouteBinding::new(
        handle,
        setup,
        &template,
        WireFormatId(41),
        RAW,
        LayoutIdentity::of::<OneByteLayout>(),
    )?;
    let route = TypedRoute::try_from_binding(&bus, binding)?;
    let binding = route.binding();
    assert!(
        binding.matches_header(&UAttributes::publish(id(2), src_a.clone())?.with_encoding(RAW))
    );
    for bad in [
        UAttributes::publish(id(3), src_a.clone())?,
        UAttributes::notification(id(4), src_a.clone(), "/A/1/1/0".parse()?)?.with_encoding(RAW),
        UAttributes::publish(id(5), src_b)?.with_encoding(RAW),
        UAttributes::publish(id(6), src_a.clone())?
            .with_sink(sink_a)
            .with_encoding(RAW),
        UAttributes::publish(id(7), src_a)?.with_encoding(EncodingId(99)),
    ] {
        assert!(!binding.matches_header(&bad));
    }
    typed_write_outlives_frame_header::<OneByteLayout, _>(&route)?.abort();
    assert_eq!(bus.free_slots(), 2);
    let waiting = WaitingLoanTransport::with_capacity(TransportId(1), 2, 64)?;
    let wait_route = waiting.prepare_route(RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        8,
    )?)?;
    loan_outlives_its_request(&waiting, wait_route)?.abort();
    assert_eq!(waiting.free_slots(), 2);
    Ok(())
}

assert_not_impl!(up_rust::ListenerGuard, up_rust::OwnedSendFailure => Clone);
assert_impl!(up_rust::ListenerGuard, up_rust::OwnedSendFuture, up_rust::OwnedSendWitness, up_rust::OwnedSendFailure, up_rust::CommitReceipt<'static>, OwnedReservation<'static>, WriteLoan<'static>, ReadLoan<'static>, FilledLoan<'static> => Send + 'static);

#[test]
fn wrapper_cannot_promote_a_different_issuer() -> TestResult {
    #[repr(transparent)]
    struct Wrapper(NetworkTransport);
    impl TransportIdentity for Wrapper {
        fn transport_id(&self) -> TransportId {
            self.0.transport_id()
        }
    }
    impl ReservationPort for Wrapper {
        fn abort_reserved(&self, t: ReservationTicket) {
            self.0.abort_reserved(t);
        }
        fn commit_reserved(
            &self,
            t: ReservationTicket,
            f: OwnedFrame,
        ) -> Result<up_rust::CommitReceipt<'_>, OwnedSendError> {
            self.0.commit_reserved(t, f)
        }
        fn commit_reserved_owned(
            self: Arc<Self>,
            t: ReservationTicket,
            f: OwnedFrame,
        ) -> Result<up_rust::CommitReceipt<'static>, OwnedSendError> {
            self.abort_reserved(t);
            Err(OwnedSendError::not_exposed(
                UCode::FailedPrecondition.into(),
                f,
            ))
        }
    }
    impl UOwnedTransport for Wrapper {
        fn reserve_owned(
            &self,
            key: RouteHandle,
            n: Option<usize>,
        ) -> BoxFuture<'_, Result<OwnedReservation<'_>, UStatus>> {
            self.0.reserve_owned(key, n)
        }
        fn receive_owned(&self, key: RouteHandle) -> BoxFuture<'_, Result<OwnedFrame, UStatus>> {
            self.0.receive_owned(key)
        }
    }
    let adapter = Arc::new(Wrapper(NetworkTransport::new(
        TransportId(71),
        LocalAuthority::unnamed(),
    )?));
    let budget = OwnedBudget::new()
        .with_sender_limit(1)
        .with_receiver_limit(1)
        .with_return_limit(1)
        .with_work_limit(1)
        .with_max_payload_bytes(8);
    let key = adapter.0.prepare_owned_route(OwnedRouteConfig::new(
        RouteDirection::Bidirectional,
        &topic()?,
        None,
        budget,
    )?);
    let handle = TransportHandle::new(adapter.transport_id()).with_owned(adapter.clone())?;
    assert_eq!(
        downstream::code(block_on(handle.reserve_owned_static(key, None))),
        Some(UCode::FailedPrecondition)
    );
    assert_eq!(adapter.0.open_reservations(), 0);
    Ok(())
}

#[test]
fn display_sources_and_raw_ok_refusal_projections() -> TestResult {
    assert_eq!(Capability::Owned.to_string(), "owned");
    assert_eq!(
        OwnedRouteError::ZeroWorkLimit.to_string(),
        "the work limit is 0"
    );
    assert_eq!("dev1".parse::<LocalAuthority>()?.to_string(), "dev1");
    let refused = CommitError::not_exposed(UStatus::fail(UCode::Unavailable, "link down"));
    assert_eq!(
        refused.to_string(),
        "commit refused with UNAVAILABLE: link down: no receiver has seen the frame"
    );
    assert_eq!(
        refused.source().ok_or("the status")?.to_string(),
        "UNAVAILABLE: link down"
    );

    let uncertain = CommitError::try_new(
        UStatus::fail(UCode::Unavailable, "link down"),
        Exposure::Uncertain,
    )
    .map_err(|s| s.to_string())?;
    assert_eq!(uncertain.status().canonical_code(), Some(UCode::Unknown));
    assert!(!uncertain.status().code().is_retryable());
    assert_eq!(
        uncertain.raw_status_for_diagnostics().canonical_code(),
        Some(UCode::Unavailable)
    );
    assert_eq!(
        uncertain.to_string(),
        "commit refused with UNKNOWN (diagnostic cause: UNAVAILABLE: link down): a receiver may have seen the frame"
    );
    assert_eq!(
        uncertain
            .source()
            .ok_or("the diagnostic status")?
            .to_string(),
        "UNAVAILABLE: link down"
    );
    let uncertain_owned = OwnedSendError::new(
        UStatus::fail(UCode::Unavailable, "link down"),
        Exposure::Uncertain,
        OwnedFrame::from_parts(header(1, false)?, None)?,
    );
    assert_eq!(
        uncertain_owned.status().canonical_code(),
        Some(UCode::Unknown)
    );
    assert!(!uncertain_owned.status().code().is_retryable());
    assert_eq!(
        uncertain_owned.to_string(),
        "owned commit refused with UNKNOWN (diagnostic cause: UNAVAILABLE: link down): a receiver may have seen the frame, the frame is returned"
    );

    let ok_msg = UStatus::with_details(UCode::Ok, Some("broken".to_owned()), Vec::new());
    let down = UStatus::fail(UCode::Unavailable, "down");
    let check_broken = |text: &str| {
        assert!(!text.contains("OK") && text.contains("INTERNAL: broken"));
    };

    let commit = CommitError::not_exposed(UStatus::ok());
    assert_eq!(commit.status().canonical_code(), Some(UCode::Internal));
    assert!(!commit.to_string().contains("OK"));

    let owned_err = OwnedSendError::not_exposed(
        ok_msg.clone(),
        OwnedFrame::from_parts(header(1, false)?, None)?,
    );
    assert_eq!(owned_err.status().canonical_code(), Some(UCode::Internal));
    check_broken(&owned_err.to_string());

    let fill_transport = FillCause::<UStatus>::Transport(ok_msg.clone());
    check_broken(&fill_transport.to_string());
    assert_eq!(
        fill_transport.source().ok_or("src")?.to_string(),
        "INTERNAL"
    );
    assert_eq!(
        fill_transport.into_status().canonical_code(),
        Some(UCode::Internal)
    );
    assert_eq!(
        FillCause::<UStatus>::Transport(down.clone())
            .source()
            .map(ToString::to_string)
            .as_deref(),
        Some("UNAVAILABLE: down")
    );

    let fill_refused = FillRefused::Status(ok_msg.clone());
    check_broken(&fill_refused.to_string());
    assert_eq!(fill_refused.source().ok_or("src")?.to_string(), "INTERNAL");
    assert_eq!(
        FillRefused::Status(down)
            .source()
            .map(ToString::to_string)
            .as_deref(),
        Some("UNAVAILABLE: down")
    );

    let token_refused = TokenRefused {
        status: ok_msg.clone(),
        token: None,
    };
    check_broken(&token_refused.to_string());

    let route_err = RouteForwardError::Receive(ok_msg);
    assert_eq!(route_err.status().canonical_code(), Some(UCode::Internal));
    check_broken(&route_err.to_string());
    assert_eq!(
        route_err.abandon().status().canonical_code(),
        Some(UCode::Internal)
    );
    Ok(())
}
