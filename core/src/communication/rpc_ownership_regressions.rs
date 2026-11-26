// Source-only GCR-1 regression; UNCOMPILED and UNRUN. Included inside the
// existing SDK fixture module with Scalar, NativePush, CLOCK and native_header.
// Box-owned adversarial frames intentionally test Rust liveness, not the
// production no-runtime-heap/free profile or a real middleware sample.
#[cfg(test)]
mod rpc_ownership_regressions {
    use super::*;
    use crate::transport::envelope::CustomEnvelope;
    use crate::transport::inbound::{InboundDispatch, PeerTable, RxCommon};
    use crate::transport::rpc::{Call, CallTable, ClientResponses};
    use crate::frame::header::{HeaderLimits, RxHeader, TxHeaderParts, UFrameHeaderError};
    use crate::ucode::UCode;

    struct SecondParseRefusal { prefix: &'static [u8], calls: AtomicU32 }
    impl CustomEnvelope for SecondParseRefusal {
        fn name(&self) -> &'static str { "gcr-stateful-safe-parser" }
        fn max_head_len(&self, _: usize) -> usize { 256 }
        fn head_len(&self, _: &TxHeaderParts<'_>, _: Option<usize>) -> Result<usize, UFrameHeaderError> {
            Err(UFrameHeaderError::Malformed("receive-only adversarial fixture"))
        }
        fn write_head(&self, _: &TxHeaderParts<'_>, _: Option<usize>, _: &mut [u8]) -> Result<usize, UFrameHeaderError> {
            Err(UFrameHeaderError::Malformed("receive-only adversarial fixture"))
        }
        fn parse<'a>(&self, metadata: &'a [u8], payload: PayloadBytes<'a>, limits: &HeaderLimits)
            -> Result<(RxHeader<'a>, PayloadBytes<'a>), UFrameHeaderError>
        {
            // A: calls0/1 succeed. B: pre-admission2 succeeds, final-address3 fails.
            if self.calls.fetch_add(1, SeqCst) == 3 {
                return Err(UFrameHeaderError::Malformed("second parse refused"));
            }
            crate::frame::header::parse_header(self.prefix, metadata, limits).map(|h| (h, payload))
        }
    }
    struct BoxOwner { metadata: &'static [u8], value: std::boxed::Box<Scalar> }
    impl Frame for BoxOwner {
        fn encoded_metadata(&self) -> &[u8] { self.metadata }
        fn payload(&self) -> Option<LoanedPayload<'_>> {
            // SAFETY: Scalar is the existing initialized transparent-u32 fixture.
            // Its Box allocation lives for self's borrow, has exactly4 initialized
            // bytes, and is never mutated through any other alias while borrowed.
            let bytes = unsafe { core::slice::from_raw_parts(core::ptr::from_ref(&*self.value).cast::<u8>(), 4) };
            Some(LoanedPayload::new(bytes, PayloadLoanProvenance::OpaqueTransportLoan))
        }
        fn peer(&self) -> PeerRef { PeerRef::UNKNOWN }
    }
    fn id(n: u64) -> UUID {
        UUID::try_from_wire_pair((crate::transport::tests::WALL_MS << 16) | 0x7000,
            0x8000_0000_0000_0000 | n).unwrap()
    }
    fn response_header(memory: &crate::memory::StartupMemory,
        agreement: &crate::payload::agreement::NativeAgreement, source: &UUri,
        sink: &UUri, reqid: &UUID, n: u64) -> &'static [u8]
    {
        let identity = agreement.resolve::<Scalar>().unwrap();
        let message_id = id(n);
        let parts = TxHeaderParts { kind: UMessageType::Response, priority: Some(UPriority::CS4),
            id: &message_id, reqid: Some(reqid), ttl: None, comm_status: Some(UCode::Ok),
            permission_level: None, source, sink: Some(sink), token: None,
            traceparent: None, payload_encoding: Some(identity.encoding), native_type_token: identity.native_type_token };
        let mut prefix = [MaybeUninit::uninit(); 256];
        let prefix_len = crate::wire::render_selected_prefix(crate::wire::STABLE_CONTAINER_WIRE_ID,
            crate::wire::STABLE_CONTAINER_PAYLOAD_FAMILY_ID, &mut prefix).unwrap();
        // SAFETY: render_selected_prefix initialized exactly prefix_len bytes.
        let prefix = unsafe { core::slice::from_raw_parts(prefix.as_ptr().cast::<u8>(), prefix_len) };
        let target = memory.bytes(crate::frame::header::header_len(prefix, &parts).unwrap()).unwrap();
        crate::frame::header::write_header_uninit(prefix, &parts, target).unwrap();
        // SAFETY: the writer initialized this whole extent in permanent startup memory.
        unsafe { core::slice::from_raw_parts(target.as_ptr().cast::<u8>(), target.len()) }
    }

    struct IdentifiedOwner {
        owner: BoxOwner,
        peer: PeerRef,
        drops: &'static AtomicU32,
    }
    impl Frame for IdentifiedOwner {
        fn encoded_metadata(&self) -> &[u8] { self.owner.encoded_metadata() }
        fn payload(&self) -> Option<LoanedPayload<'_>> { self.owner.payload() }
        fn peer(&self) -> PeerRef { self.peer }
    }
    impl Drop for IdentifiedOwner {
        fn drop(&mut self) { self.drops.fetch_add(1, SeqCst); }
    }

    // [utest->req~ssr-peer-rpc-ends~1]
    #[test]
    fn g2_retained_response_peer_mismatch_drops_only_the_rejected_owner() {
        static REGION: StartupRegion<{ 1 << 20 }> = StartupRegion::new();
        static DROPS: AtomicU32 = AtomicU32::new(0);
        let memory = REGION.claim().unwrap();
        let topic = TestUri(1).get_resource_uri(0x8001);
        let source = TestUri(2).get_resource_uri(1);
        let sink = TestUri(1).get_source_uri();
        let (agreement, _) = native_header(&memory, &topic);
        let request = id(501);
        let header = response_header(&memory, agreement, &source, &sink, &request, 601);
        let setup = TransportSetup::lending_on(&memory, &CLOCK, NativePush { fault: false }).unwrap();
        let role = Subscriber::<Scalar>::on(&setup, topic)
            .wire(crate::wire::NativeWire::new(agreement)).build().unwrap();
        let base = &role.route.common;
        let table = CallTable::<Scalar>::place(&memory, 1, 4, true, &[], None,
            setup.shared().lifetime_policy()).unwrap();
        let common = RxCommon::new(base.name, base.id, base.binding_route,
            Some(UMessageType::Response), source, Some(sink), &[], Envelope::UFrameFields,
            base.admitted, HeaderLimits { max_token_len: 0 }, PeerTable::new_in(&memory, 2).unwrap(),
            base.qos, base.heap, base.deviations, base.shared);
        let responses: &'static ClientResponses<Scalar> = memory.place(ClientResponses { common, table }).unwrap();
        let a = PeerRef { peer: 42, incarnation: 7 };
        let wrong = IdentifiedOwner { owner: BoxOwner { metadata: header,
            value: std::boxed::Box::new(Scalar(99)) },
            peer: PeerRef { peer: 43, incarnation: 19 }, drops: &DROPS };
        let right = IdentifiedOwner { owner: BoxOwner { metadata: header,
            value: std::boxed::Box::new(Scalar(73)) }, peer: a, drops: &DROPS };
        let runtime = setup.enter_runtime().unwrap();
        let _role = role.activate(&runtime).unwrap();
        // Private fixture supplies a known destination to test that predicate.
        // It does NOT establish a public send destination-binding protocol.
        let index = table.reserve(&request, crate::platform::Monotonic(u64::MAX), a).unwrap();
        // SAFETY: reserve transferred this exact table's sole in-range raw
        // obligation, adopted here exactly once. responses/shared belong to the
        // initialized same table/context; no other Call or index return exists.
        let mut call: Call<Scalar, InPlace> = unsafe {
            Call::from_reserved(table, responses, responses.common.shared, index)
        };
        assert_eq!(responses.deliver_retained(RetainedFrame::new(wrong)),
            Err(crate::transport::ReceiveError::NoMatchingCall));
        assert_eq!(DROPS.load(SeqCst), 1);
        assert!(call.__taken_payload().is_err());
        assert!(call.try_response().unwrap().is_none());
        responses.deliver_retained(RetainedFrame::new(right)).unwrap();
        assert_eq!(DROPS.load(SeqCst), 1);
        assert_eq!(call.__taken_payload().unwrap().0, 73);
        assert!(call.try_response().unwrap().is_some());
        drop(call);
        assert_eq!(DROPS.load(SeqCst), 2);
    }

    /// A retained owner that drops its own call from inside the delivery: on
    /// the read made at its final address, in DELIVERING, it ends the call the
    /// thread-local holds, so that call is abandoned while its response lands.
    struct AbandoningOwner { owner: BoxOwner, reads: AtomicU32, drops: &'static AtomicU32 }
    std::thread_local! {
        static ABANDONED_CALL: core::cell::RefCell<Option<Call<Scalar, InPlace>>> =
            const { core::cell::RefCell::new(None) };
    }
    impl Frame for AbandoningOwner {
        fn encoded_metadata(&self) -> &[u8] {
            if self.reads.fetch_add(1, SeqCst) == 1 {
                ABANDONED_CALL.with(|call| drop(call.borrow_mut().take()));
            }
            self.owner.encoded_metadata()
        }
        fn payload(&self) -> Option<LoanedPayload<'_>> { self.owner.payload() }
        fn peer(&self) -> PeerRef { PeerRef::UNKNOWN }
    }
    impl Drop for AbandoningOwner {
        fn drop(&mut self) { self.drops.fetch_add(1, SeqCst); }
    }
    static CLEARS: AtomicU32 = AtomicU32::new(0);
    fn clear_counter(_: &crate::transport::RouteWake, event: crate::transport::wake::WakeEvent) {
        if event == crate::transport::wake::WakeEvent::Clear { CLEARS.fetch_add(1, SeqCst); }
    }

    // CALLBACK-002 over the unsafe RPC hand-off (finish_delivery's shared
    // branch and CallTable::finish_due_cleanup): an abandoned delivery in a
    // shared pass keeps frame, registration and slot; the route's own cleanup
    // then drops the frame exactly once, clears once and frees the slot. On a
    // route-own pass the deliverer cleans at once. Miri-checkable.
    #[test]
    fn rpc_abandoned_shared_delivery_leaves_cleanup_due_and_own_cleanup_finishes_once() {
        static REGION: StartupRegion<{ 1 << 20 }> = StartupRegion::new();
        static DROPS: AtomicU32 = AtomicU32::new(0);
        let memory = REGION.claim().unwrap();
        let topic = TestUri(1).get_resource_uri(0x8001);
        let source = TestUri(2).get_resource_uri(1);
        let sink = TestUri(1).get_source_uri();
        let (agreement, _) = native_header(&memory, &topic);
        let requests = [id(701), id(702)];
        let headers = [response_header(&memory, agreement, &source, &sink, &requests[0], 801),
            response_header(&memory, agreement, &source, &sink, &requests[1], 802)];
        let setup = TransportSetup::lending_on(&memory, &CLOCK, NativePush { fault: false }).unwrap();
        let role = Subscriber::<Scalar>::on(&setup, topic)
            .wire(crate::wire::NativeWire::new(agreement)).build().unwrap();
        let base = &role.route.common;
        let table = CallTable::<Scalar>::place(&memory, 1, 4, true, &[], None,
            setup.shared().lifetime_policy()).unwrap();
        let common = RxCommon::new(base.name, base.id, base.binding_route,
            Some(UMessageType::Response), source, Some(sink), &[], Envelope::UFrameFields,
            base.admitted, HeaderLimits { max_token_len: 0 }, PeerTable::new_in(&memory, 2).unwrap(),
            base.qos, base.heap, base.deviations, base.shared);
        let responses: &'static ClientResponses<Scalar> = memory.place(ClientResponses { common, table }).unwrap();
        let runtime = setup.enter_runtime().unwrap();
        let _role = role.activate(&runtime).unwrap();
        for (ordinal, pass) in [crate::transport::inbound::Pass::Shared, crate::transport::inbound::Pass::Own]
            .into_iter().enumerate()
        {
            let index = table.reserve(&requests[ordinal], crate::platform::Monotonic(u64::MAX),
                PeerRef::UNKNOWN).unwrap();
            // SAFETY: reserve just transferred this table's sole in-range raw
            // obligation, adopted here exactly once; responses/shared are the
            // same table's initialized context. Only the call returns it.
            let call: Call<Scalar, InPlace> = unsafe {
                Call::from_reserved(table, responses, responses.common.shared, index)
            };
            call.__wake().unwrap().install_hook(clear_counter);
            ABANDONED_CALL.with(|slot| *slot.borrow_mut() = Some(call));
            let drops = DROPS.load(SeqCst);
            let clears = CLEARS.load(SeqCst);
            let owner = AbandoningOwner {
                owner: BoxOwner { metadata: headers[ordinal], value: std::boxed::Box::new(Scalar(5)) },
                reads: AtomicU32::new(0),
                drops: &DROPS,
            };
            responses.deliver_retained_pulled_in(RetainedFrame::new(owner), pass).unwrap();
            assert!(ABANDONED_CALL.with(|slot| slot.borrow().is_none()), "the call was dropped mid-delivery");
            match pass {
                crate::transport::inbound::Pass::Shared => {
                    assert_eq!(DROPS.load(SeqCst), drops, "no frame destructor inside the shared pass");
                    assert_eq!(CLEARS.load(SeqCst), clears, "no hook inside the shared pass");
                    // The slot is still held: a reservation finishes the due
                    // cleanup first (one drop, one clear), then gets the slot.
                    let next = table.reserve(&id(799), crate::platform::Monotonic(u64::MAX), PeerRef::UNKNOWN).unwrap();
                    assert_eq!(next, index);
                    assert_eq!(DROPS.load(SeqCst), drops + 1);
                    assert_eq!(CLEARS.load(SeqCst), clears + 1);
                    table.finish_due_cleanup();
                    assert_eq!(DROPS.load(SeqCst), drops + 1, "never a second destruction");
                    // SAFETY: reserve just transferred this sole obligation.
                    drop(unsafe { Call::<Scalar, InPlace>::from_reserved(table, responses, responses.common.shared, next) });
                }
                crate::transport::inbound::Pass::Own => {
                    assert_eq!(DROPS.load(SeqCst), drops + 1, "the deliverer cleaned at once");
                    assert_eq!(CLEARS.load(SeqCst), clears + 1);
                }
            }
        }
        assert!(table.reserve(&id(798), crate::platform::Monotonic(u64::MAX), PeerRef::UNKNOWN).is_ok());
    }

    static DUE_CLEARS: AtomicU32 = AtomicU32::new(0);
    fn due_clear_counter(_: &crate::transport::RouteWake, event: crate::transport::wake::WakeEvent) {
        if event == crate::transport::wake::WakeEvent::Clear { DUE_CLEARS.fetch_add(1, SeqCst); }
    }

    // R5-01 (RES-1) over the unsafe RPC hand-off (CallTable::release_due and
    // the CLEANUP_DUE claim): two serialized-class calls whose owners end
    // inside native work run no frame destructor and no clear hook there, and a
    // nested own cleanup is deferred too. Both slots stay charged; the table's
    // next own operation outside native work (a reservation) finishes each
    // cleanup exactly once, then reuses a slot. Miri-checkable.
    // [utest->req~ssr-heap-slot-types~3]
    #[test]
    fn rpc_calls_ended_inside_native_work_leave_cleanup_due_until_the_tables_next_operation() {
        use crate::platform::context::{self, NativeScope};
        static REGION: StartupRegion<{ 1 << 20 }> = StartupRegion::new();
        static DROPS: AtomicU32 = AtomicU32::new(0);
        let memory = REGION.claim().unwrap();
        let topic = TestUri(1).get_resource_uri(0x8001);
        let source = TestUri(2).get_resource_uri(1);
        let sink = TestUri(1).get_source_uri();
        let (agreement, _) = native_header(&memory, &topic);
        let requests = [id(901), id(902)];
        let headers = [response_header(&memory, agreement, &source, &sink, &requests[0], 911),
            response_header(&memory, agreement, &source, &sink, &requests[1], 912)];
        let setup = TransportSetup::lending_on(&memory, &CLOCK, NativePush { fault: false }).unwrap();
        let role = Subscriber::<Scalar>::on(&setup, topic)
            .wire(crate::wire::NativeWire::new(agreement)).build().unwrap();
        let base = &role.route.common;
        let table = CallTable::<Scalar>::place(&memory, 2, 4, true, &[], None,
            setup.shared().lifetime_policy()).unwrap();
        let common = RxCommon::new(base.name, base.id, base.binding_route,
            Some(UMessageType::Response), source, Some(sink), &[], Envelope::UFrameFields,
            base.admitted, HeaderLimits { max_token_len: 0 }, PeerTable::new_in(&memory, 2).unwrap(),
            base.qos, base.heap, base.deviations, base.shared);
        let responses: &'static ClientResponses<Scalar> = memory.place(ClientResponses { common, table }).unwrap();
        let runtime = setup.enter_runtime().unwrap();
        let _role = role.activate(&runtime).unwrap();
        assert!(!table.is_native_class(), "this fixture's cells are serialized-class");
        let first = table.reserve(&requests[0], crate::platform::Monotonic(u64::MAX), PeerRef::UNKNOWN).unwrap();
        // SAFETY: reserve just transferred this table's sole in-range raw
        // obligation, adopted here exactly once; responses/shared are the same
        // table's initialized context. Only the call returns it.
        let first_call: Call<Scalar, InPlace> = unsafe {
            Call::from_reserved(table, responses, responses.common.shared, first)
        };
        let second = table.reserve(&requests[1], crate::platform::Monotonic(u64::MAX), PeerRef::UNKNOWN).unwrap();
        // SAFETY: as above, for the second reservation.
        let second_call: Call<Scalar, InPlace> = unsafe {
            Call::from_reserved(table, responses, responses.common.shared, second)
        };
        for (call, header, value) in [(&first_call, headers[0], 41), (&second_call, headers[1], 42)] {
            call.__wake().unwrap().install_hook(due_clear_counter);
            responses.deliver_retained(RetainedFrame::new(IdentifiedOwner {
                owner: BoxOwner { metadata: header, value: std::boxed::Box::new(Scalar(value)) },
                peer: PeerRef::UNKNOWN,
                drops: &DROPS,
            })).unwrap();
        }
        let (drops, clears) = (DROPS.load(SeqCst), DUE_CLEARS.load(SeqCst));
        {
            let _native = NativeScope::enter();
            assert!(context::inside_native_work());
            drop(first_call);
            drop(second_call);
            table.finish_due_cleanup();
            assert_eq!(DROPS.load(SeqCst), drops, "no frame destructor inside native work");
            assert_eq!(DUE_CLEARS.load(SeqCst), clears, "no clear hook inside native work");
        }
        assert!(!context::inside_native_work(), "the scope restored the context");
        assert_eq!(DROPS.load(SeqCst), drops, "ending the scope finishes nothing");
        let next = table.reserve(&id(903), crate::platform::Monotonic(u64::MAX), PeerRef::UNKNOWN).unwrap();
        assert!(next == first || next == second, "a finished slot is reused");
        assert_eq!(DROPS.load(SeqCst), drops + 2, "each retained response destroyed once");
        assert_eq!(DUE_CLEARS.load(SeqCst), clears + 2, "each registration cleared once");
        table.finish_due_cleanup();
        assert_eq!(DROPS.load(SeqCst), drops + 2, "never a second destruction");
        // SAFETY: reserve just transferred this sole obligation.
        drop(unsafe { Call::<Scalar, InPlace>::from_reserved(table, responses, responses.common.shared, next) });
        let other = table.reserve(&id(904), crate::platform::Monotonic(u64::MAX), PeerRef::UNKNOWN).unwrap();
        // SAFETY: as above.
        drop(unsafe { Call::<Scalar, InPlace>::from_reserved(table, responses, responses.common.shared, other) });
        assert_eq!(DROPS.load(SeqCst), drops + 2);
    }

    #[test]
    fn rpc_retained_parse_error_after_reuse_never_exposes_previous_payload() {
        static REGION: StartupRegion<{ 1 << 20 }> = StartupRegion::new();
        let memory = REGION.claim().unwrap();
        let topic = TestUri(1).get_resource_uri(0x8001);
        let source = TestUri(2).get_resource_uri(1);
        let sink = TestUri(1).get_source_uri();
        let (agreement, _) = native_header(&memory, &topic);
        let requests = [id(1), id(2), id(3)];
        let headers = [response_header(&memory, agreement, &source, &sink, &requests[0], 101),
            response_header(&memory, agreement, &source, &sink, &requests[1], 102),
            response_header(&memory, agreement, &source, &sink, &requests[2], 103)];
        let prefix_len = crate::wire::exact_prefix_len(crate::wire::STABLE_CONTAINER_WIRE_ID,
            crate::wire::STABLE_CONTAINER_PAYLOAD_FAMILY_ID, headers[0]).unwrap();
        let parser = memory.place(SecondParseRefusal { prefix: &headers[0][..prefix_len], calls: AtomicU32::new(0) }).unwrap();
        let setup = TransportSetup::lending_on(&memory, &CLOCK, NativePush { fault: false }).unwrap();
        // Reuse existing qualified fixture geometry/platform and native wire admission.
        // This separate receive-only table tests the private RPC ownership boundary;
        // it does not claim setup admission of the deliberately partial custom profile.
        let role = Subscriber::<Scalar>::on(&setup, topic).wire(crate::wire::NativeWire::new(agreement)).build().unwrap();
        let base = &role.route.common;
        let table = CallTable::<Scalar>::place(&memory, 1, 4, true, &[], None, setup.shared().lifetime_policy()).unwrap();
        let common = RxCommon::new(base.name, base.id, base.binding_route,
            Some(UMessageType::Response), source, Some(sink), &[], Envelope::Custom(parser),
            base.admitted, HeaderLimits { max_token_len: 0 }, PeerTable::new_in(&memory, 1).unwrap(),
            base.qos, base.heap, base.deviations, base.shared);
        let responses: &'static ClientResponses<Scalar> = memory.place(ClientResponses { common, table }).unwrap();
        let owners = [BoxOwner { metadata: headers[0], value: std::boxed::Box::new(Scalar(73)) },
            BoxOwner { metadata: headers[1], value: std::boxed::Box::new(Scalar(91)) },
            BoxOwner { metadata: headers[2], value: std::boxed::Box::new(Scalar(117)) }];
        let runtime = setup.enter_runtime().unwrap();
        let _role = role.activate(&runtime).unwrap();
        let mut previous = None;
        for (ordinal, owner) in owners.into_iter().enumerate() {
            let index = table.reserve(&requests[ordinal], crate::platform::Monotonic(u64::MAX), crate::transport::PeerRef::UNKNOWN).unwrap();
            if let Some(old) = previous { assert_eq!(index, old); }
            previous = Some(index);
            // SAFETY: reserve just returned the sole obligation for this table.
            // responses and shared are its initialized route context. Only call
            // owns the return after adoption; the loop never returns index itself.
            let mut call: Call<Scalar, InPlace> = unsafe {
                Call::from_reserved(table, responses, responses.common.shared, index)
            };
            assert!(call.__taken_payload().is_err());
            responses.deliver_retained(RetainedFrame::new(owner)).unwrap();
            if ordinal == 1 {
                assert_eq!(parser.calls.load(SeqCst), 4);
                // This independent safe accessor is used BEFORE try_response.
                // On old source it can create a reference into freed owner A.
                assert!(call.__taken_payload().is_err());
                assert!(call.try_response().is_err());
                assert!(call.__taken_payload().is_err());
            } else {
                assert_eq!(call.__taken_payload().unwrap().0, if ordinal == 0 { 73 } else { 117 });
            }
            drop(call); // destroy the complete boxed owner before slot reuse
        }
        assert_eq!(parser.calls.load(SeqCst), 6);
    }

    // PAIR-03: an in-place route decodes nothing, but its report still lists
    // its wire, with the wire's decode class and no declaration or policy, so
    // the wire is a contributor to each whole-route guarantee. Before source4
    // the list was empty and the wire contributor was missing.
    #[test]
    fn an_in_place_route_report_lists_its_wire_as_a_contributor() {
        use crate::transport::{Contributor, DecodedValues, ValueGuarantee, WireDirection};
        static REGION: StartupRegion<{ 1 << 20 }> = StartupRegion::new();
        let memory = REGION.claim().unwrap();
        let topic = TestUri(1).get_resource_uri(0x8001);
        let (agreement, _) = native_header(&memory, &topic);
        let setup = TransportSetup::lending_on(&memory, &CLOCK, NativePush { fault: false }).unwrap();
        let role = Subscriber::<Scalar>::on(&setup, topic).wire(crate::wire::NativeWire::new(agreement)).build().unwrap();
        let runtime = setup.enter_runtime().unwrap();
        let _role = role.activate(&runtime).unwrap();
        let report = runtime.routes().first().copied().unwrap();
        assert_eq!(report.allocation.direction, WireDirection::Decode);
        assert_eq!(report.allocation.values, DecodedValues::NotOwned);
        assert_eq!(report.allocation.wires.len(), 1);
        let entry = report.allocation.wires.first().copied().unwrap();
        assert_eq!(entry.heap, crate::wire::RuntimeHeap::None);
        assert!(entry.declaration.is_none() && entry.policy.is_none());
        for guarantee in [ValueGuarantee::NoPanicDestruction, ValueGuarantee::NonWaitingRelease,
            ValueGuarantee::NonWaitingAcquisition, ValueGuarantee::RecoverableAllocation] {
            assert!(report.contributors(guarantee).any(|state| state.contributor
                == Contributor::Wire { wire: entry.wire, direction: WireDirection::Decode }));
            assert!(!report.contributors(guarantee).any(|state| matches!(state.contributor, Contributor::Provider { .. })),
                "a heap-free in-place wire names no provider");
        }
    }
}
