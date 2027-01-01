// SPDX-License-Identifier: Apache-2.0
//! Public caller checks for send cancellation, listener delivery and asynchronous ownership.
#![forbid(unsafe_code)]

mod downstream;

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use downstream::network::NetworkTransport;
use downstream::{Recorder, TestResult, Yield, block_on, lock, message, poll_once, topic};
use up_rust::transport::spi::{ReservationPort, ReservationTicket, owned_reservation};
use up_rust::{
    BoxFuture, ByteChunk, CommitError, CommitReceipt, Exposure, ListenerGuard, LocalAuthority,
    OwnedFrame, OwnedPayload, OwnedReservation, OwnedSendError, RouteHandle, SendFuture,
    TransportHandle, TransportId, TransportIdentity, TransportOrigin, UCode, UListener, UMessage,
    UOwnedTransport, UStatus, UTransport, UUri,
};

fn classic_bus(id: u64) -> Result<NetworkTransport, UStatus> {
    NetworkTransport::new(TransportId(id), LocalAuthority::unnamed())
}

#[derive(Default)]
struct Fast {
    received: Mutex<Option<UMessage>>,
    fallback: AtomicUsize,
}

impl UListener for Fast {
    fn try_on_receive(&self, message: UMessage) -> Result<(), UMessage> {
        *lock(&self.received) = Some(message);
        Ok(())
    }

    fn on_receive(&self, _: UMessage) -> BoxFuture<'_, ()> {
        self.fallback.fetch_add(1, Ordering::Relaxed);
        Box::pin(async {})
    }
}

#[test]
fn dispatch_uses_exactly_one_listener_path() -> TestResult {
    let bus = classic_bus(2)?;
    let fast = Arc::new(Fast::default());
    let normal = Arc::new(Recorder::pausing(2));
    let sent = message(3, Some(b"one"))?;
    assert_eq!(normal.try_on_receive(sent.clone()), Err(sent.clone()));
    let _guard1 = block_on(bus.register_listener(&topic()?, None, fast.clone()))?;
    let _guard2 = block_on(bus.register_listener(&topic()?, None, normal.clone()))?;
    block_on(bus.send(sent.clone()))?;
    assert_eq!(fast.fallback.load(Ordering::Relaxed), 0);
    assert_eq!(lock(&fast.received).take(), Some(sent.clone()));
    assert_eq!(normal.finished(), [sent]);
    Ok(())
}

// One ticket, one issue and a lost acknowledgement. The future owns the frame
// starting at commit, including before the first poll.
#[derive(Default)]
struct Link {
    ticket: Mutex<Option<u64>>,
    issued: Arc<AtomicUsize>,
    aborted: AtomicUsize,
}

impl Link {
    fn issue(&self, frame: OwnedFrame) -> SendFuture<'static> {
        let issued = self.issued.clone();
        let flag = Arc::new(AtomicBool::new(false));
        let exposed = flag.clone();
        SendFuture::new(
            Box::pin(async move {
                Yield(1).await;
                exposed.store(true, Ordering::Release);
                issued.fetch_add(1, Ordering::Relaxed);
                drop(frame);
                Yield(1).await;
                Err(
                    CommitError::try_new(UCode::Unknown.into(), Exposure::Uncertain)
                        .unwrap_or_else(CommitError::not_exposed),
                )
            }),
            flag,
        )
    }

    fn commit_now(
        &self,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'static>, OwnedSendError> {
        let mut live = lock(&self.ticket);
        if *live != Some(ticket.key()) {
            return Err(OwnedSendError::not_exposed(
                UCode::FailedPrecondition.into(),
                frame,
            ));
        }
        *live = None;
        drop(live);
        Ok(CommitReceipt::Pending(self.issue(frame)))
    }
}

impl TransportIdentity for Link {
    fn transport_id(&self) -> TransportId {
        TransportId(3)
    }
}

impl UTransport for Link {
    fn send(&self, message: UMessage) -> SendFuture<'_> {
        self.issue(message.into())
    }
    fn send_owned(self: Arc<Self>, message: UMessage) -> SendFuture<'static> {
        self.issue(message.into())
    }
    fn register_listener<'a>(
        &'a self,
        _: &'a UUri,
        _: Option<&'a UUri>,
        _: Arc<dyn UListener>,
    ) -> BoxFuture<'a, Result<ListenerGuard, UStatus>> {
        Box::pin(async { Err(UCode::Unimplemented.into()) })
    }
}

impl ReservationPort for Link {
    fn commit_reserved(
        &self,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'_>, OwnedSendError> {
        self.commit_now(ticket, frame)
    }

    fn commit_reserved_owned(
        self: Arc<Self>,
        ticket: ReservationTicket,
        frame: OwnedFrame,
    ) -> Result<CommitReceipt<'static>, OwnedSendError> {
        self.commit_now(ticket, frame)
    }
    fn abort_reserved(&self, ticket: ReservationTicket) {
        let mut live = lock(&self.ticket);
        if *live == Some(ticket.key()) {
            *live = None;
            self.aborted.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl UOwnedTransport for Link {
    fn reserve_owned(
        &self,
        _: RouteHandle,
        len: Option<usize>,
    ) -> BoxFuture<'_, Result<OwnedReservation<'_>, UStatus>> {
        Box::pin(async move {
            let mut live = lock(&self.ticket);
            if live.is_some() {
                return Err(UCode::ResourceExhausted.into());
            }
            let ticket = ReservationTicket::try_issue(len)?;
            *live = Some(ticket.key());
            Ok(owned_reservation(self, ticket))
        })
    }
    fn receive_owned(&self, _: RouteHandle) -> BoxFuture<'_, Result<OwnedFrame, UStatus>> {
        Box::pin(async { Err(UCode::Unimplemented.into()) })
    }
}

#[test]
fn handle_preserves_both_refusal_classes() -> TestResult {
    let link = Arc::new(Link::default());
    let handle = TransportHandle::new(link.transport_id());
    let absent = block_on(handle.send(message(4, None)?))
        .err()
        .ok_or("classic absent")?;
    assert_eq!(absent.exposure(), Exposure::NotExposed);
    assert_eq!(absent.status().canonical_code(), Some(UCode::Unimplemented));
    let handle = handle.with_classic(link.clone())?;
    let lost = block_on(handle.send(message(5, None)?))
        .err()
        .ok_or("lost ack")?;
    assert_eq!(lost.exposure(), Exposure::Uncertain);
    assert_eq!(lost.status().canonical_code(), Some(UCode::Unknown));
    assert_eq!(link.issued.load(Ordering::Relaxed), 1);
    assert_eq!(
        SendFuture::from_ready(Err(lost)).exposure(),
        Exposure::Uncertain
    );
    assert_eq!(
        SendFuture::from_ready(Err(absent)).exposure(),
        Exposure::NotExposed
    );

    let mut before = handle.send(message(7, None)?);
    assert!(poll_once(Pin::new(&mut before)).is_pending());
    assert_eq!(before.cancel(), Exposure::NotExposed);
    assert_eq!(link.issued.load(Ordering::Relaxed), 1);
    let mut after = handle.send(message(8, None)?);
    let witness = after.witness();
    assert_eq!(witness.exposure(), Exposure::NotExposed);
    assert!(poll_once(Pin::new(&mut after)).is_pending());
    assert!(poll_once(Pin::new(&mut after)).is_pending());
    assert_eq!(after.exposure(), Exposure::Uncertain);
    drop(after);
    assert_eq!(witness.exposure(), Exposure::Uncertain);
    assert_eq!(link.issued.load(Ordering::Relaxed), 2);
    Ok(())
}

#[test]
fn pending_cuts_and_completion_preserve_exposure_and_credit() -> TestResult {
    let link = Link::default();
    let transport: &dyn UOwnedTransport = &link;
    let route = RouteHandle::new(TransportOrigin(3), 0, 0);
    for cut in 0..=3 {
        let room = block_on(transport.reserve_owned(route, None))?;
        let mut receipt = room
            .commit(message(cut, None)?.into())
            .map_err(|e| e.abandon())?;
        assert!(matches!(receipt, CommitReceipt::Pending(_)));
        assert!(lock(&link.ticket).is_none());
        assert_eq!(receipt.exposure(), Some(Exposure::NotExposed));
        if cut >= 1 {
            assert!(poll_once(Pin::new(&mut receipt)).is_pending());
            assert_eq!(receipt.exposure(), Some(Exposure::NotExposed));
        }
        if cut >= 2 {
            assert!(poll_once(Pin::new(&mut receipt)).is_pending());
            assert_eq!(receipt.exposure(), Some(Exposure::Uncertain));
        }
        if cut == 3 {
            let err = block_on(receipt)
                .err()
                .ok_or("lost acknowledgement credited")?;
            assert_eq!(err.status().canonical_code(), Some(UCode::Unknown));
            assert_eq!(err.exposure(), Exposure::Uncertain);
        } else {
            drop(receipt);
        }
        assert_eq!(
            link.issued.load(Ordering::Relaxed),
            match cut {
                0 | 1 => 0,
                2 => 1,
                _ => 2,
            }
        );
        assert_eq!(link.aborted.load(Ordering::Relaxed), 0);
    }
    drop(block_on(transport.reserve_owned(route, None))?);
    assert_eq!(link.aborted.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn move_chunks_and_share_checked_nested_views() -> TestResult {
    let bytes = b"private".to_vec();
    let ptr = bytes.as_ptr();
    let mut chunks = OwnedPayload::from_chunks(vec![bytes, Vec::new(), vec![42]])
        .try_into_chunks()?
        .into_iter();
    let chunk = ByteChunk::from(chunks.next().ok_or("lost chunk")?);
    assert_eq!(chunk.as_ptr(), ptr);
    assert_eq!(chunks.collect::<Vec<_>>(), [vec![], vec![42]]);
    let clone = chunk.clone();
    assert_eq!(chunk.as_ptr(), clone.as_ptr());
    let view = chunk.slice(1, 6).ok_or("view")?;
    assert!(
        view.slice(2, 1).is_none()
            && view.slice(0, usize::MAX).is_none()
            && view.slice(0, 6).is_none()
    );
    assert_eq!(view.slice(5, 5).as_deref(), Some(&b""[..]));
    assert!(!format!("{chunk:?}").contains("private"));
    drop((chunk, clone));
    assert_eq!(view.slice(1, 4).as_deref(), Some(&b"iva"[..]));
    assert_eq!(ByteChunk::from_owner(*b"rivat"), view);
    assert_eq!(
        OwnedPayload::from_byte_chunks(vec![view]),
        OwnedPayload::from_chunks(vec![b"ri".to_vec(), vec![], b"vat".to_vec()])
    );
    Ok(())
}

#[test]
fn pending_success_cancel_and_issued_refusal_preserve_exposure() -> TestResult {
    struct IssuedDuringCancel(Arc<AtomicBool>);
    impl Drop for IssuedDuringCancel {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let flag = Arc::new(AtomicBool::new(false));
    let guard = IssuedDuringCancel(flag.clone());
    let send = SendFuture::new(
        Box::pin(async move {
            let _guard = guard;
            std::future::pending().await
        }),
        flag,
    );
    assert_eq!(send.exposure(), Exposure::NotExposed);
    assert_eq!(
        CommitReceipt::Pending(send).cancel(),
        Some(Exposure::Uncertain)
    );

    assert_eq!(
        SendFuture::from_ready(Ok(())).exposure(),
        Exposure::Uncertain
    );
    let mut receipt = CommitReceipt::Pending(SendFuture::not_exposed(Box::pin(async { Ok(()) })));
    assert!(!receipt.is_committed() && receipt.exposure() == Some(Exposure::NotExposed));
    assert!(matches!(
        poll_once(Pin::new(&mut receipt)),
        std::task::Poll::Ready(Ok(()))
    ));
    assert!(receipt.is_committed() && receipt.exposure().is_none() && receipt.cancel().is_none());

    let issued = Arc::new(AtomicBool::new(true));
    let send = up_rust::SendFuture::new(
        Box::pin(async { Err(CommitError::not_exposed(UCode::PermissionDenied.into())) }),
        issued,
    );
    let mut receipt = CommitReceipt::Pending(send);
    let witness = receipt.witness().ok_or("missing witness")?;
    for _ in 0..2 {
        let refused = block_on(&mut receipt).err().ok_or("unexpected success")?;
        assert_eq!(
            (refused.exposure(), refused.status().canonical_code()),
            (Exposure::Uncertain, Some(UCode::Unknown))
        );
        assert!(!refused.status().code().is_retryable());
        assert_eq!(
            refused.raw_status_for_diagnostics().canonical_code(),
            Some(UCode::PermissionDenied)
        );
    }
    assert_eq!(receipt.cancel(), Some(Exposure::Uncertain));
    assert_eq!(witness.exposure(), Exposure::Uncertain);

    // Late witness upgrades mask every retryable status class to non-retryable `UNKNOWN`.
    for code in [
        UCode::Unavailable,
        UCode::ResourceExhausted,
        UCode::DeadlineExceeded,
        UCode::Aborted,
    ] {
        let raw = UStatus::fail(code, "retryable after handoff");
        let issued_flag = Arc::new(AtomicBool::new(true));
        let raw_for_fut = raw.clone();
        let upgraded = block_on(SendFuture::new(
            Box::pin(async move { Err(CommitError::not_exposed(raw_for_fut)) }),
            issued_flag,
        ))
        .err()
        .ok_or("expected upgraded refusal")?;
        assert_eq!(upgraded.exposure(), Exposure::Uncertain);
        assert_eq!(upgraded.status().canonical_code(), Some(UCode::Unknown));
        assert!(!upgraded.status().code().is_retryable());
        assert_eq!(upgraded.raw_status_for_diagnostics(), &raw);

        let clean_flag = Arc::new(AtomicBool::new(false));
        let raw_for_clean = raw.clone();
        let pre_handoff = block_on(SendFuture::new(
            Box::pin(async move { Err(CommitError::not_exposed(raw_for_clean)) }),
            clean_flag,
        ))
        .err()
        .ok_or("expected pre-handoff refusal")?;
        assert_eq!(pre_handoff.exposure(), Exposure::NotExposed);
        assert_eq!(pre_handoff.status(), &raw);
        assert!(pre_handoff.status().code().is_retryable());
    }
    Ok(())
}

#[test]
fn shared_range_pointer_and_last_drop() -> TestResult {
    struct Region(Vec<u8>, Arc<AtomicUsize>);
    impl up_rust::StableByteOwner for Region {
        fn as_bytes(&self) -> &[u8] {
            &self.0
        }
    }
    impl Drop for Region {
        fn drop(&mut self) {
            self.1.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let bytes = b"x-secret-data-y".to_vec();
    let ptr = bytes.as_ptr().wrapping_add(2);
    let chunk = ByteChunk::from_shared(Region(bytes, drops.clone()));
    let view = chunk
        .slice(1, 14)
        .and_then(|v| v.slice(1, 12))
        .ok_or("range")?;
    assert_eq!(view.try_as_slice()?.as_ptr(), ptr);
    let bus = classic_bus(86)?;
    let fast = Arc::new(Fast::default());
    let slow = Arc::new(Recorder::pausing(1));
    let a = block_on(bus.register_listener(&topic()?, None, fast.clone()))?;
    let b = block_on(bus.register_listener(&topic()?, None, slow.clone()))?;
    let msg = UMessage::publish_with(downstream::id(1), topic()?, downstream::RAW, view)?;
    block_on(bus.send(msg))?;
    for m in slow
        .finished()
        .into_iter()
        .chain(lock(&fast.received).take())
    {
        assert_eq!(m.try_payload()?.ok_or("missing")?.as_ptr(), ptr);
        let frame = OwnedFrame::from(m);
        assert_eq!(frame.try_payload_len()?, Some(11));
        let part = frame
            .into_parts()
            .1
            .ok_or("payload")?
            .into_byte_chunks()
            .pop()
            .ok_or("chunk")?;
        assert_eq!(part.try_as_slice()?.as_ptr(), ptr);
    }
    block_on(a.unregister())?;
    block_on(b.unregister())?;
    drop(chunk);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(slow);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn owned_witness_issue_race() -> TestResult {
    use up_rust::{OwnedSendFailure, UOwnedTransportExt};
    let route = RouteHandle::new(TransportOrigin(2), 0, 0);
    for polls in 0..=3 {
        let link = Arc::new(Link::default());
        let mut operation =
            UOwnedTransportExt::send_owned(link.clone(), route, message(6, None)?.into());
        let witness = operation.witness();
        for _ in 0..polls {
            if let std::task::Poll::Ready(r) = poll_once(Pin::new(&mut operation)) {
                assert!(
                    matches!(r,Err(OwnedSendFailure::Completion(e)) if e.exposure()==Exposure::Uncertain)
                );
                break;
            }
        }
        let expected = if polls >= 2 {
            Exposure::Uncertain
        } else {
            Exposure::NotExposed
        };
        assert_eq!(operation.cancel(), expected);
        assert_eq!(witness.exposure(), expected);
        assert_eq!(link.issued.load(Ordering::Relaxed), usize::from(polls >= 2));
        assert!(lock(&link.ticket).is_none());
    }
    let link = Arc::new(Link::default());
    let reservation = block_on(link.reserve_owned(route, None))?;
    let msg = message(8, Some(b"recover"))?;
    let ptr = msg.try_payload()?.ok_or("missing")?.as_ptr();
    let operation = UOwnedTransportExt::send_owned(link.clone(), route, msg.into());
    let witness = operation.witness();
    let Err(OwnedSendFailure::Returned(e)) = block_on(operation) else {
        return Err("lost reservation refusal".into());
    };
    assert_eq!(
        e.frame()
            .payload()
            .ok_or("rope")?
            .try_chunks()?
            .into_iter()
            .next()
            .ok_or("payload")?
            .as_ptr(),
        ptr
    );
    assert_eq!(witness.exposure(), Exposure::NotExposed);
    drop(reservation);
    Ok(())
}

// A deliberately broken owner. The visible range still fits a one-byte
// truncation, so validating only its end offset would miss the change.
#[derive(Clone, Default)]
struct RegionProbe {
    reads: Arc<AtomicUsize>,
    mode: Arc<AtomicUsize>,
}

impl up_rust::StableByteOwner for RegionProbe {
    fn as_bytes(&self) -> &[u8] {
        self.reads.fetch_add(1, Ordering::Relaxed);
        match self.mode.load(Ordering::Relaxed) {
            0 => b"B_",
            1 => b"B",
            2 => b"",
            3 => b"B__",
            _ => b"X_",
        }
    }
}

impl RegionProbe {
    fn segment(&self) -> Result<ByteChunk, &'static str> {
        ByteChunk::from_shared(self.clone())
            .slice(0, 1)
            .ok_or("slice")
    }

    fn take_reads(&self) -> usize {
        self.reads.swap(0, Ordering::Relaxed)
    }
}

#[test]
fn every_conversion_observes_each_segment_once() -> TestResult {
    let probe = RegionProbe::default();
    let segment = probe.segment()?;
    let rope = || OwnedPayload::from_byte_chunks(vec![segment.clone(), segment.clone()]);
    assert_eq!(probe.take_reads(), 1);
    assert_eq!((rope().try_len()?, probe.take_reads()), (2, 2));
    assert_eq!(
        (rope().try_to_bytes()?, probe.take_reads()),
        (b"BB".to_vec(), 2)
    );
    assert_eq!(
        (rope().try_chunks()?, probe.take_reads()),
        (vec![&b"B"[..], &b"B"[..]], 2)
    );
    let input = rope();
    let views = input.try_io_slices()?;
    assert!(views.iter().all(|v| &**v == b"B") && probe.take_reads() == 2);
    assert_eq!(
        (rope().try_into_chunks()?, probe.take_reads()),
        (vec![b"B".to_vec(), b"B".to_vec()], 2)
    );
    assert_eq!(
        (rope().try_into_bytes()?, probe.take_reads()),
        (b"BB".to_vec(), 2)
    );
    let frame = OwnedFrame::from_parts(downstream::header(1, true)?, Some(rope()))?;
    assert_eq!(frame.try_into_message()?.try_payload()?, Some(&b"BB"[..]));
    assert_eq!(probe.take_reads(), 2);
    assert_eq!(
        (
            rope() == OwnedPayload::from_vec(b"BB".to_vec()),
            probe.take_reads()
        ),
        (true, 2)
    );
    let msg = UMessage::from_byte_chunk(downstream::header(2, true)?, Some(segment.clone()))?;
    let msg = OwnedFrame::from(msg).try_into_message()?;
    assert_eq!(probe.take_reads(), 1);
    assert_eq!(
        (msg.try_into_parts()?.1, probe.take_reads()),
        (Some(vec![b'B']), 1)
    );
    // Extent validation cannot authenticate an equal-length substitution.
    probe.mode.store(4, Ordering::Relaxed);
    assert_eq!(
        (segment.try_into_vec()?, probe.take_reads()),
        (b"X".to_vec(), 1)
    );
    assert!(views.iter().all(|v| &**v == b"B"));
    Ok(())
}

#[test]
fn broken_head_middle_and_tail_refuse_before_io_and_return_every_owner() -> TestResult {
    use std::io::Write;
    for position in 0..3 {
        for mode in 1..=3 {
            let probe = RegionProbe::default();
            let head = b"A".to_vec();
            let ptr = head.as_ptr();
            let mut parts = vec![ByteChunk::from(head), ByteChunk::from(b"C")];
            parts.insert(position, probe.segment()?);
            let rope = OwnedPayload::from_byte_chunks(parts);
            probe.mode.store(mode, Ordering::Relaxed);
            let invalid = UStatus::from(UCode::FailedPrecondition);
            assert_eq!(rope.try_len(), Err(invalid.clone()));
            assert_eq!(rope.checked_contiguous(), Err(invalid.clone()));
            assert_eq!(rope.try_to_bytes(), Err(invalid.clone()));
            assert_eq!(rope.try_chunks(), Err(invalid.clone()));
            let mut sink = Vec::new();
            let result = rope
                .try_io_slices()
                .map(|views| sink.write_vectored(&views));
            assert_eq!(result.err(), Some(invalid.clone()));
            assert!(sink.is_empty());
            assert_ne!(rope, OwnedPayload::from_vec(b"AC".to_vec()));
            let err = rope.try_into_chunks().err().ok_or("partial chunks")?;
            assert_eq!(err.status(), &invalid);
            let (_, rope) = err.into_parts();
            let err = rope.try_into_bytes().err().ok_or("partial bytes")?;
            assert_eq!(err.status(), &invalid);
            let frame =
                OwnedFrame::from_parts(downstream::header(3, true)?, Some(err.into_parts().1))?;
            let err = frame.try_into_message().err().ok_or("partial message")?;
            assert_eq!(err.status(), &invalid);
            assert_eq!(err.input().id(), downstream::id(3));
            let frame = err.into_parts().1;
            let link = Link::default();
            let route = RouteHandle::new(TransportOrigin(3), 0, 0);
            let room = block_on(link.reserve_owned(route, Some(3)))?;
            let err = room.commit(frame).err().ok_or("published")?;
            assert_eq!(err.status(), &invalid);
            assert_eq!(err.exposure(), Exposure::NotExposed);
            assert_eq!(link.issued.load(Ordering::Relaxed), 0);
            assert_eq!(link.aborted.load(Ordering::Relaxed), 1);
            assert!(lock(&link.ticket).is_none());
            probe.mode.store(0, Ordering::Relaxed);
            let rope = err.into_parts().1.into_parts().1.ok_or("lost payload")?;
            let chunks = rope.try_into_chunks()?;
            assert_eq!(chunks.len(), 3);
            assert_eq!(
                chunks
                    .iter()
                    .find(|c| *c == b"A")
                    .ok_or("lost head")?
                    .as_ptr(),
                ptr
            );
            assert_eq!(chunks.get(position).ok_or("lost owner")?, b"B");
            assert!(chunks.iter().any(|c| c == b"C"));
        }
    }
    Ok(())
}

#[test]
fn failed_message_conversion_preserves_the_view_and_never_decodes() -> TestResult {
    struct Count(AtomicUsize);
    impl up_rust::WireDecoder<()> for Count {
        fn decode(&self, _: &[u8]) -> Result<(), UStatus> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }
    let decoder = Count(AtomicUsize::new(0));
    let probe = RegionProbe::default();
    let part = probe.segment()?;
    let ptr = part.try_as_slice()?.as_ptr();
    probe.mode.store(3, Ordering::Relaxed);
    let error = part.try_into_vec().err().ok_or("invalid vector")?;
    let (status, part) = error.into_parts();
    assert_eq!(status, UStatus::from(UCode::FailedPrecondition));
    let msg = UMessage::from_byte_chunk(downstream::header(5, true)?, Some(part))?;
    assert_eq!(msg.decode(&decoder), Err(status.clone()));
    assert_eq!(msg.decode_optional(&decoder), Err(status.clone()));
    assert_eq!(decoder.0.load(Ordering::Relaxed), 0);
    let error = msg.try_into_parts().err().ok_or("invalid parts")?;
    assert_eq!(error.status(), &status);
    let frame = OwnedFrame::from(error.into_parts().1);
    let error = frame.try_into_message().err().ok_or("invalid singleton")?;
    assert_eq!(error.status(), &status);
    probe.mode.store(0, Ordering::Relaxed);
    let msg = error.into_parts().1.try_into_message()?;
    assert_eq!(msg.try_payload()?.ok_or("missing")?.as_ptr(), ptr);
    assert_eq!(msg.try_into_parts()?.1, Some(b"B".to_vec()));
    Ok(())
}

#[test]
fn checked_conversions_preserve_presence_unique_vectors_and_cancel() -> TestResult {
    use up_rust::UOwnedTransportExt;
    let absent = OwnedFrame::from(message(1, None)?).try_into_message()?;
    assert_eq!(absent.try_into_parts()?.1, None);
    for chunks in [vec![], vec![vec![]], vec![vec![], vec![]]] {
        let rope = OwnedPayload::from_chunks(chunks);
        let n = rope.chunk_count();
        assert_eq!(
            (
                rope.try_len()?,
                rope.try_chunks()?.len(),
                rope.try_io_slices()?.len()
            ),
            (0, n, n)
        );
        assert_eq!(rope.checked_contiguous()?.is_some(), n <= 1);
        let msg =
            OwnedFrame::from_parts(downstream::header(2, true)?, Some(rope))?.try_into_message()?;
        assert_eq!(msg.try_payload()?, Some(&[][..]));
        assert_eq!(msg.try_into_parts()?.1, Some(Vec::new()));
    }
    let body = b"unique".to_vec();
    let ptr = body.as_ptr();
    let body = OwnedPayload::from_vec(body).try_into_bytes()?;
    assert_eq!(body.as_ptr(), ptr);
    let msg = UMessage::from_parts(downstream::header(3, true)?, Some(body))?;
    let returned = msg.try_into_parts()?.1.ok_or("body")?;
    assert_eq!(returned.as_ptr(), ptr);

    let probe = RegionProbe::default();
    let link = Arc::new(Link::default());
    let route = RouteHandle::new(TransportOrigin(3), 0, 0);
    let rope = OwnedPayload::from_byte_chunks(vec![ByteChunk::from(b"A"), probe.segment()?]);
    let frame = OwnedFrame::from_parts(downstream::header(6, true)?, Some(rope))?;
    let mut op = UOwnedTransportExt::send_owned(link.clone(), route, frame);
    assert!(poll_once(Pin::new(&mut op)).is_pending());
    assert_eq!(Arc::strong_count(&probe.mode), 2);
    assert!(probe.take_reads() > 1);
    probe.mode.store(1, Ordering::Relaxed);
    assert_eq!(op.cancel(), Exposure::NotExposed);
    assert_eq!(
        (
            probe.take_reads(),
            Arc::strong_count(&probe.mode),
            link.issued.load(Ordering::Relaxed)
        ),
        (0, 1, 0)
    );
    assert!(lock(&link.ticket).is_none());
    Ok(())
}
