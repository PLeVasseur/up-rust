//! An RPC call whose deadline clock cannot be read, at each read of it: the
//! start read (`RpcClient::reserve`), a poll's read, a service pass's read
//! for the call's route, and a response's acceptance-event read
//! (`CallTable::begin_delivery`, on its copied and retained paths). Each read
//! goes through `call_clock`, or, for the pass, through the same guard. Two
//! more tests keep a call pending while a read of the same clock by another
//! reader fails.
//!
//! Every test but `a_failed_acceptance_read_ends_a_call_only_on_its_full_identity`,
//! which works on a call table alone, builds a real RPC client on a transport
//! over its own `FaultPlatform` and `NullHandoff` (which carries no frame), and
//! enters runtime mode. The two tests of a failed read taken by another reader
//! build a second such transport over the same `FaultPlatform`, whose
//! platform guard both transports share. A response is a whole frame built
//! here with the call's own request ID, read from its slot, and is delivered
//! through the route itself (the route's own pass) or through `RuntimePort` (a
//! shared pass). `fail_monotonic(n)` fails the next `n` calls of `try_now`,
//! which each guarded read makes once; a test that fails a single read says
//! why that read is the first on its path. Nothing here runs the deadline
//! worker.
//!
//! What these tests do not show: a failed read taken by another reader other
//! than another transport's runtime wait; a comparison of a good reading with
//! a call's deadline at the acceptance event (no such comparison is made).

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::expect_used,
    clippy::indexing_slicing
)]

extern crate std;

use super::{phase, with_phase, Call, CallTable, ARMED, COMPLETE, FREE, TIMED_OUT};
use crate::communication::two_mode::{RpcClient, Subscriber};
use crate::communication::LocalUriProvider;
use crate::frame::header::{write_header, TxHeaderParts};
use crate::memory::{StartupMemory, StartupRegion};
use crate::platform::fault::{FaultPlatform, UNTIL_CLEARED};
use crate::platform::{MonotonicGuard, Platform};
use crate::transport::binding::{InboundRoute, PeerRef, ReplyToken, RuntimePort};
use crate::transport::deadline_service::service_pass;
use crate::transport::tests::{NullHandoff, StaticFrame, TestUri, TestWire, ENCODING};
use crate::transport::{
    CallError, InboundFrame, PayloadBytes, ReceiveError, SendError, TransportRuntime,
    TransportSetup,
};
use crate::uattributes::{UMessageType, UPriority};
use crate::uuid::UUID;
use core::time::Duration;
use std::boxed::Box;
use std::vec::Vec;

const START_NS: u64 = 1_000_000_000;
const WALL_MS: u64 = 1_700_000_000_000;
const REGION: usize = 1 << 18;
/// Every call's time-to-live; the test that lets a deadline pass advances the
/// clock to it.
const TTL: Duration = Duration::from_millis(10);
/// The responses route is the transport's first receive route.
const RESPONSES: InboundRoute = InboundRoute(0);
/// The subscriber of `a_ttl_zero_frame_is_accepted_while_the_clock_fails`.
const SUBSCRIBED: InboundRoute = InboundRoute(1);
/// The failed reads armed for a failure that another reader sees: more than
/// any of those tests takes, so that the reads left over can be counted.
const WINDOW: u32 = 8;
/// What a guarded read gives while `fail_monotonic` fails it.
const READ_FAILED: crate::platform::ClockFailure =
    crate::platform::ClockFailure::Read(crate::platform::ClockError::Os { code: -1 });

/// A transport over `clock` with one RPC client (`max_in_flight` calls) and,
/// with `subscriber`, one subscriber, in runtime mode.
struct Rpc {
    _memory: StartupMemory,
    runtime: TransportRuntime,
    client: RpcClient<u32, u32>,
    subscriber: Option<Subscriber<u32>>,
}

fn rpc(
    clock: &'static FaultPlatform,
    region: &'static StartupRegion<REGION>,
    max_in_flight: usize,
    subscriber: bool,
) -> Rpc {
    let memory = region.claim().unwrap();
    let setup = TransportSetup::handoff_on(&memory, clock, NullHandoff).unwrap();
    let client = RpcClient::<u32, u32>::on(&setup, &TestUri(1), TestUri(2).get_resource_uri(1))
        .wire(TestWire { fail_encode: false })
        .max_in_flight(max_in_flight)
        .ttl(TTL)
        .build()
        .unwrap();
    let subscribed = subscriber.then(|| {
        Subscriber::<u32>::on(&setup, TestUri(2).get_resource_uri(0x8001))
            .wire(TestWire { fail_encode: false })
            .build()
            .unwrap()
    });
    let runtime = setup.enter_runtime().unwrap();
    let client = client.activate(&runtime).unwrap();
    let subscriber = subscribed.map(|role| role.activate(&runtime).unwrap());
    Rpc {
        _memory: memory,
        runtime,
        client,
        subscriber,
    }
}

impl Rpc {
    fn port(&self) -> RuntimePort {
        RuntimePort {
            core: self.runtime.core,
        }
    }
}

/// The call's slot's full state word.
fn state(call: &Call<u32>) -> u64 {
    slot_state(call.table, call.index)
}

fn slot_state(table: &CallTable<u32>, index: u32) -> u64 {
    table.slots[index as usize].metadata.state()
}

/// A whole frame (`NativeWholeFrame`) with these header parts and payload, in
/// leaked test memory so that a retained frame can hold it.
fn frame(parts: &TxHeaderParts<'_>, payload: &[u8]) -> &'static [u8] {
    // With no prefix, `write_header` writes the field block's length (four
    // bytes), then the block.
    let mut header = [0_u8; 260];
    let written = write_header(&[], parts, &mut header).unwrap();
    let fields = &header[4..written.len];
    let fields_len = fields.len();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"UPFE");
    bytes.extend_from_slice(&[1, 1, 0, 0]);
    bytes.extend_from_slice(&u32::try_from(fields_len).unwrap().to_le_bytes());
    bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    bytes.extend_from_slice(fields);
    bytes.extend_from_slice(payload);
    Box::leak(bytes.into_boxed_slice())
}

/// A response to `call` carrying `value`, addressed as the client's responses
/// route admits it: from the method, to the client.
fn response(call: &Call<u32>, value: u32) -> &'static [u8] {
    let snapshot = call.table.slots[call.index as usize].metadata.snapshot();
    let reqid = UUID::try_from_wire_pair(snapshot.msb, snapshot.lsb).unwrap();
    let id = UUID::try_from_wire_pair((WALL_MS << 16) | 0x7000, 0x8000_0000_0000_0999).unwrap();
    let source = TestUri(2).get_resource_uri(1);
    let sink = TestUri(1).get_source_uri();
    frame(
        &TxHeaderParts {
            kind: UMessageType::Response,
            priority: Some(UPriority::CS4),
            id: &id,
            reqid: Some(&reqid),
            ttl: None,
            comm_status: None,
            permission_level: None,
            source: &source,
            sink: Some(&sink),
            token: None,
            traceparent: None,
            payload_encoding: Some(ENCODING),
            native_type_token: None,
        },
        &value.to_le_bytes(),
    )
}

fn copied(bytes: &'static [u8]) -> InboundFrame<'static> {
    InboundFrame {
        metadata: &[],
        payload: PayloadBytes::one(bytes),
        peer: PeerRef::UNKNOWN,
        reply: ReplyToken(0),
    }
}

/// Delivers a response through the responses route itself: the route's own pass.
fn deliver_own(call: &Call<u32>, bytes: &'static [u8]) -> Result<(), ReceiveError> {
    call.responses.deliver(copied(bytes))
}

/// The value of `call`'s response, if it has one now.
fn take(call: &mut Call<u32>) -> Result<Option<u32>, CallError> {
    call.try_response().map(|reply| reply.map(|reply| *reply))
}

/// A call whose start read fails is not sent: `reserve` refuses before any
/// slot is claimed, so the request route counts nothing and the one call slot
/// stays free for the next call. The successful call after it shows that a
/// send is counted (`carried`), so the unchanged counters are not vacuous.
#[test]
fn a_call_is_not_sent_when_its_start_read_fails() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 1, false);
    let sent = f.client.counters();
    let received = f.client.response_counters();
    // `invoke` takes no guarded read before `reserve`'s: its ID reads the wall clock.
    CLOCK.fail_monotonic(1);
    assert!(matches!(
        f.client.invoke(&1),
        Err(CallError::NotSent(SendError::ClockUnavailable))
    ));
    assert_eq!(f.client.counters(), sent, "nothing was sent or refused");
    assert_eq!(f.client.response_counters(), received);
    // The clock reads again: the one slot was never claimed.
    let call = f.client.invoke(&2).unwrap();
    assert_eq!(phase(state(&call)), ARMED);
    assert_eq!(f.client.counters().carried, sent.carried + 1);
    assert!(matches!(
        f.client.invoke(&3),
        Err(CallError::SlotsExhausted)
    ));
}

/// A pending call whose poll cannot read its deadline clock ends `TimedOut`.
/// After the clock reads again it stays ended: a response is refused as
/// `NoMatchingCall`, counted refused once, and the next poll is `TimedOut`.
#[test]
fn a_call_whose_poll_read_fails_ends_timed_out_and_refuses_a_later_response() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 1, false);
    let mut call = f.client.invoke(&1).unwrap();
    let armed = state(&call);
    assert_eq!(phase(armed), ARMED);
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    assert!(matches!(take(&mut call), Err(CallError::TimedOut)));
    CLOCK.fail_monotonic(0);
    assert_eq!(state(&call), with_phase(armed, TIMED_OUT));
    let received = f.client.response_counters();
    assert_eq!(
        deliver_own(&call, response(&call, 7)),
        Err(ReceiveError::NoMatchingCall)
    );
    assert_eq!(f.client.response_counters().refused, received.refused + 1);
    assert_eq!(f.client.response_counters().carried, received.carried);
    assert!(matches!(take(&mut call), Err(CallError::TimedOut)));
    assert_eq!(state(&call), with_phase(armed, TIMED_OUT));
}

/// A response committed before the poll's read fails is kept: the poll
/// returns it, not `TimedOut`.
#[test]
fn a_response_committed_before_a_failed_poll_read_is_kept() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 1, false);
    let mut call = f.client.invoke(&1).unwrap();
    deliver_own(&call, response(&call, 7)).unwrap();
    assert_eq!(phase(state(&call)), COMPLETE);
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    assert_eq!(take(&mut call).unwrap(), Some(7));
    CLOCK.fail_monotonic(0);
}

/// One reading may serve several bounded operations: a service pass whose
/// read for the RPC route fails ends both ARMED calls of that route, and only
/// those. The pass counts each once (`completed_items`) and records each
/// call's wake; a second failing pass ends and counts nothing more. A
/// response to either call is then refused, and each poll is `TimedOut`.
#[test]
fn a_failed_route_read_in_a_pass_ends_both_armed_calls_of_that_route() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 3, false);
    let mut first = f.client.invoke(&1).unwrap();
    let mut second = f.client.invoke(&2).unwrap();
    let (a, b) = (state(&first), state(&second));
    // The one route's read is the pass's first guarded read.
    CLOCK.fail_monotonic(1);
    let pass = service_pass(f.runtime.core, None);
    assert_eq!(pass.completed_items, 2, "each ended call counted once");
    assert_eq!(state(&first), with_phase(a, TIMED_OUT));
    assert_eq!(state(&second), with_phase(b, TIMED_OUT));
    for call in [&first, &second] {
        assert!(call.table.slots[call.index as usize]
            .wake
            .deferred_pending());
    }
    // The third slot was never reserved and is not touched.
    let free = (0..3)
        .find(|i| *i != first.index && *i != second.index)
        .unwrap();
    assert_eq!(phase(slot_state(first.table, free)), FREE);
    CLOCK.fail_monotonic(1);
    let again = service_pass(f.runtime.core, None);
    assert_eq!(again.completed_items, 0, "no second count");
    for call in [&first, &second] {
        assert_eq!(
            deliver_own(call, response(call, 7)),
            Err(ReceiveError::NoMatchingCall)
        );
    }
    assert!(matches!(take(&mut first), Err(CallError::TimedOut)));
    assert!(matches!(take(&mut second), Err(CallError::TimedOut)));
}

/// A response whose acceptance-event read fails completes nothing: the
/// binding gets `NoMatchingCall`, the call is `TIMED_OUT` (its full state word
/// keeps its generation), and after the clock reads again the same response
/// is refused and the poll is `TimedOut`. Delivered through `RuntimePort`, a
/// shared pass, on the copied path; the slot was used once before, so the
/// call's generation is not zero.
#[test]
fn a_response_whose_acceptance_read_fails_completes_nothing() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 1, false);
    drop(f.client.invoke(&1).unwrap());
    let mut call = f.client.invoke(&2).unwrap();
    let armed = state(&call);
    assert_ne!(armed >> 8, 0, "a reused slot");
    let bytes = response(&call, 7);
    let received = f.client.response_counters();
    // The delivery's first two guarded reads are the port's arrival sample and
    // the acceptance read (parsing and admission read none), so both fail.
    CLOCK.fail_monotonic(2);
    assert_eq!(
        f.port().deliver(RESPONSES, copied(bytes)),
        Err(ReceiveError::NoMatchingCall)
    );
    assert_eq!(state(&call), with_phase(armed, TIMED_OUT));
    assert!(call.table.slots[call.index as usize]
        .wake
        .deferred_pending());
    assert_eq!(
        f.port().deliver(RESPONSES, copied(bytes)),
        Err(ReceiveError::NoMatchingCall)
    );
    assert_eq!(f.client.response_counters().refused, received.refused + 2);
    assert_eq!(f.client.response_counters().carried, received.carried);
    assert!(matches!(take(&mut call), Err(CallError::TimedOut)));
    assert_eq!(state(&call), with_phase(armed, TIMED_OUT));
}

/// As above, on the retained path (`deliver_frame`): the frame is refused and
/// its owner dropped, and the call is `TIMED_OUT`.
#[test]
fn a_retained_response_whose_acceptance_read_fails_completes_nothing() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 1, false);
    let mut call = f.client.invoke(&1).unwrap();
    let armed = state(&call);
    let bytes = response(&call, 7);
    // As above: the arrival sample and the acceptance read both fail.
    CLOCK.fail_monotonic(2);
    assert_eq!(
        f.port().deliver_frame(
            RESPONSES,
            StaticFrame {
                bytes,
                peer: PeerRef::UNKNOWN,
            }
        ),
        Err(ReceiveError::NoMatchingCall)
    );
    assert_eq!(state(&call), with_phase(armed, TIMED_OUT));
    assert!(matches!(take(&mut call), Err(CallError::TimedOut)));
}

/// With two ARMED calls, a response whose acceptance read fails ends only the
/// call it matches. The other call stays ARMED with its state word unchanged,
/// and its own response, accepted on a good read, completes it. Both slots
/// were used once before. The response is for the call in the later slot, so
/// a scan that ended the first ARMED slot it met, whatever its identity, would
/// end the other call.
#[test]
fn a_failed_acceptance_read_ends_only_the_call_its_response_matches() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 2, false);
    drop((f.client.invoke(&1).unwrap(), f.client.invoke(&2).unwrap()));
    let x = f.client.invoke(&3).unwrap();
    let y = f.client.invoke(&4).unwrap();
    let (mut later, mut other) = if x.index > y.index { (x, y) } else { (y, x) };
    let (a, b) = (state(&later), state(&other));
    assert!(a >> 8 != 0 && b >> 8 != 0, "reused slots");
    CLOCK.fail_monotonic(1);
    assert_eq!(
        deliver_own(&later, response(&later, 7)),
        Err(ReceiveError::NoMatchingCall)
    );
    assert_eq!(state(&later), with_phase(a, TIMED_OUT));
    assert_eq!(state(&other), b, "the other call is untouched");
    deliver_own(&other, response(&other, 8)).unwrap();
    assert_eq!(take(&mut other).unwrap(), Some(8));
    assert!(matches!(take(&mut later), Err(CallError::TimedOut)));
}

/// The identity a failed acceptance read ends, at the call table: each
/// request-ID word and, for a call bound to a peer, the response's exact peer.
/// A response that differs in one of them ends nothing, and its slot's state
/// word is unchanged; the exact response ends the call `TIMED_OUT`. The table
/// has no transport, so the read is a closure that fails.
#[test]
fn a_failed_acceptance_read_ends_a_call_only_on_its_full_identity() {
    use super::super::envelope::ParsedFrame;
    use super::super::inbound::Pass;
    use crate::frame::header::RxHeader;
    use crate::platform::{ClockError, ClockFailure};
    static MEMORY: StartupRegion<16384> = StartupRegion::new();
    let memory = MEMORY.claim().unwrap();
    let table = CallTable::<u32>::place(
        &memory,
        1,
        4,
        false,
        &[],
        None,
        super::super::LifetimePolicy::new(16).unwrap(),
    )
    .unwrap();
    let (msb, lsb) = (0x7000, 0x8000_0000_0000_0001);
    let bound = PeerRef {
        peer: 42,
        incarnation: 7,
    };
    let index = table
        .reserve(
            &UUID::try_from_wire_pair(msb, lsb).unwrap(),
            crate::platform::Monotonic(START_NS),
            bound,
        )
        .unwrap();
    let armed = slot_state(table, index);
    assert_eq!(phase(armed), ARMED);
    let parsed = |reqid: UUID| ParsedFrame {
        header: RxHeader::assemble(
            UMessageType::Response,
            None,
            reqid.clone(),
            Some(reqid),
            None,
            None,
            None,
            crate::uri::UUri::try_from_wire_parts("", 0x0001_0001, 1, 1).unwrap(),
            None,
            Some(ENCODING),
            None,
            0,
            None,
            None,
        ),
        payload: PayloadBytes::one(&[1, 2, 3, 4]),
        matched: None,
    };
    let failed = || Err(ClockFailure::Read(ClockError::Os { code: -1 }));
    for (reqid, peer) in [
        (
            UUID::try_from_wire_pair(msb | 0x1_0000, lsb).unwrap(),
            bound,
        ),
        (UUID::try_from_wire_pair(msb, lsb + 1).unwrap(), bound),
        (
            UUID::try_from_wire_pair(msb, lsb).unwrap(),
            PeerRef { peer: 43, ..bound },
        ),
        (
            UUID::try_from_wire_pair(msb, lsb).unwrap(),
            PeerRef::UNKNOWN,
        ),
    ] {
        assert_eq!(
            table.complete_copied_in(&parsed(reqid), peer, Pass::Own, failed),
            Err(ReceiveError::NoMatchingCall)
        );
        assert_eq!(slot_state(table, index), armed, "no match, nothing ends");
    }
    assert_eq!(
        table.complete_copied_in(
            &parsed(UUID::try_from_wire_pair(msb, lsb).unwrap()),
            bound,
            Pass::Own,
            failed
        ),
        Err(ReceiveError::NoMatchingCall)
    );
    assert_eq!(slot_state(table, index), with_phase(armed, TIMED_OUT));
}

/// A reading below the transport's guard's mark is a failed read of a call's
/// deadline clock, though the backend reports no failure and no deadline has
/// passed: after the platform steps back below a reading the guard holds,
/// `call_clock` gives `SteppedBack`, a start is refused
/// (`NotSent(SendError::ClockUnavailable)`) and a pending call's poll ends it
/// `TimedOut`. Once the clock is back at the mark, a call starts again.
#[test]
fn a_reading_below_the_guards_mark_is_a_failed_call_read() {
    use crate::platform::{ClockFailure, Monotonic};
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 2, false);
    let mut call = f.client.invoke(&1).unwrap();
    let armed = state(&call);
    CLOCK.advance(1_000);
    // The poll's read raises the guard's mark to `START_NS + 1_000`.
    assert_eq!(take(&mut call).unwrap(), None);
    CLOCK.step_back(500);
    assert_eq!(
        super::call_clock(f.runtime.core.shared),
        Err(ClockFailure::SteppedBack {
            held: Monotonic(START_NS + 1_000),
            read: Monotonic(START_NS + 500),
        })
    );
    assert!(matches!(
        f.client.invoke(&2),
        Err(CallError::NotSent(SendError::ClockUnavailable))
    ));
    assert!(matches!(take(&mut call), Err(CallError::TimedOut)));
    assert_eq!(state(&call), with_phase(armed, TIMED_OUT));
    CLOCK.advance(500);
    let again = f.client.invoke(&3).unwrap();
    assert_eq!(phase(state(&again)), ARMED);
}

/// Work that reads no clock is not refused while the clock fails: a TTL-0
/// publish is accepted and received, with both the monotonic and the wall
/// clock failing, on a transport whose RPC call that failure ends.
#[test]
fn a_ttl_zero_frame_is_accepted_while_the_clock_fails() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 1, true);
    let mut call = f.client.invoke(&1).unwrap();
    let topic = TestUri(2).get_resource_uri(0x8001);
    let id = UUID::try_from_wire_pair((WALL_MS << 16) | 0x7000, 0x8000_0000_0000_0001).unwrap();
    let publish = frame(
        &TxHeaderParts {
            kind: UMessageType::Publish,
            priority: None,
            id: &id,
            reqid: None,
            ttl: Some(Duration::ZERO),
            comm_status: None,
            permission_level: None,
            source: &topic,
            sink: None,
            token: None,
            traceparent: None,
            payload_encoding: Some(ENCODING),
            native_type_token: None,
        },
        &9_u32.to_le_bytes(),
    );
    CLOCK.fail_monotonic(UNTIL_CLEARED);
    CLOCK.fail_wall(UNTIL_CLEARED);
    assert_eq!(f.port().deliver(SUBSCRIBED, copied(publish)), Ok(()));
    let subscriber = f.subscriber.as_ref().unwrap();
    assert_eq!(
        subscriber.try_recv().unwrap().map(|received| *received),
        Some(9)
    );
    assert!(matches!(take(&mut call), Err(CallError::TimedOut)));
    CLOCK.fail_monotonic(0);
    CLOCK.fail_wall(0);
}

/// With a clock that always reads, every outcome is the one an unguarded read
/// gave: a call is sent and armed with its deadline `TTL` after the start
/// reading; a response accepted before the deadline completes it; a pass
/// before the deadline ends nothing; a pass after it ends the call, counted
/// once; a poll after the deadline ends a call `TimedOut`; and a late response
/// is refused. The assertions use only items that also exist without the
/// guarded reads.
#[test]
fn with_a_clock_that_always_reads_rpc_outcomes_are_unchanged() {
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    let f = rpc(&CLOCK, &MEMORY, 2, false);
    let ttl = u64::try_from(TTL.as_nanos()).unwrap();

    let mut answered = f.client.invoke(&1).unwrap();
    let snapshot = answered.table.slots[answered.index as usize]
        .metadata
        .snapshot();
    assert_eq!(phase(snapshot.state), ARMED);
    assert_eq!(snapshot.deadline, START_NS + ttl);
    assert_eq!(f.client.counters().carried, 1);
    deliver_own(&answered, response(&answered, 7)).unwrap();
    assert_eq!(f.client.response_counters().carried, 1);
    assert_eq!(take(&mut answered).unwrap(), Some(7));
    drop(answered);

    let mut by_pass = f.client.invoke(&2).unwrap();
    let mut by_poll = f.client.invoke(&3).unwrap();
    let (a, b) = (state(&by_pass), state(&by_poll));
    assert_eq!(service_pass(f.runtime.core, None).completed_items, 0);
    assert_eq!(take(&mut by_poll).unwrap(), None);
    assert_eq!(state(&by_pass), a);
    CLOCK.advance(ttl);
    // At the deadline: the poll ends `by_poll`; then the pass ends `by_pass`.
    assert!(matches!(take(&mut by_poll), Err(CallError::TimedOut)));
    assert_eq!(state(&by_poll), with_phase(b, TIMED_OUT));
    assert_eq!(service_pass(f.runtime.core, None).completed_items, 1);
    assert_eq!(state(&by_pass), with_phase(a, TIMED_OUT));
    assert_eq!(service_pass(f.runtime.core, None).completed_items, 0);
    let refused = f.client.response_counters().refused;
    assert_eq!(
        deliver_own(&by_pass, response(&by_pass, 8)),
        Err(ReceiveError::NoMatchingCall)
    );
    assert_eq!(f.client.response_counters().refused, refused + 1);
    assert!(matches!(take(&mut by_pass), Err(CallError::TimedOut)));
}

/// The call's transport and a second transport, both over `clock`, whose
/// platform guard is `guard`: each reads the clock through that one guard.
fn on_one_guard(
    clock: &'static FaultPlatform,
    guard: &'static MonotonicGuard,
    regions: [&'static StartupRegion<REGION>; 2],
) -> (Rpc, Rpc) {
    let f = rpc(clock, regions[0], 1, false);
    let other = rpc(clock, regions[1], 1, false);
    for runtime in [&f.runtime, &other.runtime] {
        assert!(
            core::ptr::eq(runtime.core.shared.clock_guard(), guard),
            "each transport reads through the platform's guard"
        );
    }
    (f, other)
}

/// How many of the failed reads armed with `fail_monotonic(WINDOW)` are left.
/// It reads the clock directly (`try_now`, through no guard) until a read
/// succeeds, at most `WINDOW + 1` times, so afterwards no failure is armed
/// and the clock reads again.
fn failed_reads_left(clock: &FaultPlatform) -> u32 {
    let left = (0..=WINDOW)
        .take_while(|_| clock.try_now().is_err())
        .count();
    u32::try_from(left).unwrap()
}

/// A failed read of the clock taken by another reader does not end a pending
/// call, and the call's response, once the clock reads again, completes it.
/// The call is ARMED on one transport. The other reader is the runtime wait
/// (`wait_checked`) of a second transport over the same platform. It shares
/// the call's guard because both transports take the platform's guard, one
/// static guard for the clock, as a shipped native backend gives. (The call's
/// own transport's wait is not used: its service pass reads the clock for the
/// call's route, on the call's behalf.) While the clock fails, that wait's
/// first read fails and the wait returns the failure. The clock then
/// recovers, and the response, delivered through the route's own pass and
/// accepted on a good read, completes the call with its value.
///
/// That the call made no read while the clock failed: `WINDOW` failed reads
/// are armed, and exactly one of them is used before the clock recovers. The
/// wait returned a read's failure, which only a read of its own gives, so
/// that one read was the wait's and none was the call's. The call's state
/// word is also unchanged.
///
/// The response is accepted on a good reading of the call's deadline clock,
/// and that reading is not compared with the call's deadline. So the response
/// here arrives before that deadline (the clock does not move): this test
/// does not show what a response accepted after the deadline does.
#[test]
fn a_call_pending_across_another_readers_failed_read_completes_on_its_response() {
    static GUARD: MonotonicGuard = MonotonicGuard::new();
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS).with_shared_guard(&GUARD);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    static OTHER: StartupRegion<REGION> = StartupRegion::new();
    let (f, other) = on_one_guard(&CLOCK, &GUARD, [&MEMORY, &OTHER]);
    let mut call = f.client.invoke(&1).unwrap();
    let armed = state(&call);
    assert_eq!(phase(armed), ARMED);
    let deadline = call.table.slots[call.index as usize]
        .metadata
        .snapshot()
        .deadline;
    let received = f.client.response_counters();
    let token = other.runtime.wait_token();
    CLOCK.fail_monotonic(WINDOW);
    assert_eq!(other.runtime.wait_checked(token, TTL), Err(READ_FAILED));
    assert_eq!(
        WINDOW - failed_reads_left(&CLOCK),
        1,
        "the one read while the clock failed was the wait's: the call made none"
    );
    assert_eq!(state(&call), armed, "the call is not ended");
    assert!(
        CLOCK.now().0 < deadline,
        "the response arrives before the call's deadline"
    );
    deliver_own(&call, response(&call, 7)).unwrap();
    assert_eq!(phase(state(&call)), COMPLETE);
    assert_eq!(f.client.response_counters().carried, received.carried + 1);
    assert_eq!(f.client.response_counters().refused, received.refused);
    assert_eq!(take(&mut call).unwrap(), Some(7));
}

/// The contrast: the same schedule, except that the call polls while the
/// clock fails. The poll's read is the call's own, and its failure ends the
/// call `TimedOut`. The count of the test above sees that read: two of the
/// armed failed reads are used, the wait's and the poll's. After the clock
/// recovers, the response is refused and the call stays ended. A failed read
/// of the call's own in a service pass, or at its response's acceptance
/// event, ends it as well:
/// `a_failed_route_read_in_a_pass_ends_both_armed_calls_of_that_route` and
/// `a_response_whose_acceptance_read_fails_completes_nothing`.
#[test]
fn a_call_that_polls_during_another_readers_failed_read_is_ended() {
    static GUARD: MonotonicGuard = MonotonicGuard::new();
    static CLOCK: FaultPlatform = FaultPlatform::new(START_NS, WALL_MS).with_shared_guard(&GUARD);
    static MEMORY: StartupRegion<REGION> = StartupRegion::new();
    static OTHER: StartupRegion<REGION> = StartupRegion::new();
    let (f, other) = on_one_guard(&CLOCK, &GUARD, [&MEMORY, &OTHER]);
    let mut call = f.client.invoke(&1).unwrap();
    let armed = state(&call);
    let received = f.client.response_counters();
    let token = other.runtime.wait_token();
    CLOCK.fail_monotonic(WINDOW);
    assert_eq!(other.runtime.wait_checked(token, TTL), Err(READ_FAILED));
    assert!(matches!(take(&mut call), Err(CallError::TimedOut)));
    assert_eq!(
        WINDOW - failed_reads_left(&CLOCK),
        2,
        "the wait's read and the poll's"
    );
    assert_eq!(state(&call), with_phase(armed, TIMED_OUT));
    assert_eq!(
        deliver_own(&call, response(&call, 7)),
        Err(ReceiveError::NoMatchingCall)
    );
    assert_eq!(f.client.response_counters().refused, received.refused + 1);
    assert_eq!(f.client.response_counters().carried, received.carried);
    assert!(matches!(take(&mut call), Err(CallError::TimedOut)));
}
