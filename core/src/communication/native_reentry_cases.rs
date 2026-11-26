// SPDX-License-Identifier: Apache-2.0
// Included inside two_mode's retirement_integration_tests (R5-01, RES-1).
// White-box kernel checks of the release-due state of serialized receive
// routes: an owner that ends inside native work runs no destructor there, stays
// charged, and is released exactly once by a later operation of its own route,
// outside native work. "Inside native work" is entered directly here with the
// SDK's own scope; the facade's `tests/causal_boundary.rs` reaches the same
// state through real caller code. Box-owning values make the checks
// meaningful under Miri: a double or missed destruction, a use after release
// or a premature slot reuse is reported there.
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod native_reentry_cases {
    use super::*;
    use super::std::boxed::Box;
    use crate::platform::context::{self, NativeScope};
    use crate::transport::tests::ENCODING;
    use crate::transport::Overflow;
    use crate::uattributes::PayloadEncoding;
    use crate::wire::{
        EncodedSize, PayloadWriter, Ready, RuntimeHeap, StartupSlot, Wire, WireError, WireIdentity,
        WireInfo, WirePayloadIdentity,
    };

    /// An ordinary owning value: a decoded value owns a box. Its destructor
    /// counts the decoded values it ends.
    struct Owned {
        value: Option<Box<u32>>,
        drops: &'static AtomicU32,
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            if self.value.is_some() {
                self.drops.fetch_add(1, SeqCst);
            }
        }
    }

    /// Decodes the `u32` test frames into a boxed value, with honest
    /// allocating classes.
    #[derive(Clone, Copy)]
    struct OwnedWire {
        drops: &'static AtomicU32,
    }

    impl Wire<Owned> for OwnedWire {
        fn describe(&self) -> WireInfo {
            WireInfo::new(
                "test-owned-u32",
                WireIdentity::new("test.owned-u32", 0),
                WireIdentity::new("test.owned-u32.family", 0),
                WirePayloadIdentity::serialized(ENCODING),
                RuntimeHeap::Allocates("an owned value boxes its number"),
                RuntimeHeap::Allocates("an owned value boxes its number"),
            )
            .max_encoded_len(4)
            .exact()
        }
        fn encoded_size(&self, _: &Owned) -> EncodedSize {
            EncodedSize::Exact(4)
        }
        fn encode(&self, value: &Owned, out: &mut PayloadWriter<'_>) -> Result<(), WireError> {
            out.put(&value.value.as_deref().copied().unwrap_or(0).to_le_bytes())
        }
        fn init_slot<'s>(&self, slot: StartupSlot<'s, Owned>) -> Ready<'s, Owned> {
            slot.write(Owned { value: None, drops: self.drops })
        }
        fn decode(&self, _: PayloadEncoding, bytes: &[u8], into: &mut Owned) -> Result<(), WireError> {
            let number = u32::from_le_bytes(bytes.try_into().map_err(|_| WireError::InvalidBits)?);
            into.value = Some(Box::new(number));
            Ok(())
        }
    }

    /// These checks open the SDK's scope directly, on a transport with only a
    /// serialized route. A native route's setup is what admits a backend, and
    /// with none governing a scope marks nothing; so admit here, as such a
    /// setup would, instead of relying on another test's native route.
    fn admitted() {
        context::admit_native_route().expect("a backend governs this test target");
    }

    /// Frames are built in startup memory, so before `enter_runtime` seals it.
    fn frames<const N: usize>(memory: &crate::memory::StartupMemory, topic: &UUri, numbers: [u32; N])
        -> [&'static [u8]; N]
    {
        numbers.map(|number| whole_frame(memory, topic, &number.to_le_bytes()))
    }

    fn push(route: &'static crate::transport::inbound::TypedInbound<Owned, Encoded>, bytes: &'static [u8]) {
        route.deliver_retained(RetainedFrame::new(StaticFrame { bytes, peer: PeerRef::UNKNOWN })).unwrap();
    }

    // [utest->req~ssr-heap-slot-types~3]
    // Two leases end inside native work: nothing is destroyed there, both stay
    // charged and due, a nested take is refused, and neither the end of the
    // scope nor the explicit delivery releases them. The route's next own
    // operation outside native work (a third lease's drop) releases all three,
    // each once, and the slots are reused.
    #[test]
    fn res1_kernel_serialized_leases_ended_inside_native_work_are_released_once_by_the_route() {
        admitted();
        static REGION: StartupRegion<{ 1 << 19 }> = StartupRegion::new();
        static DROPS: AtomicU32 = AtomicU32::new(0);
        let memory = REGION.claim().unwrap();
        let topic = TestUri(1).get_resource_uri(0x8001);
        let setup = TransportSetup::lending_on(&memory, &CLOCK, PushLending).unwrap();
        let role = Subscriber::<Owned>::on(&setup, topic.clone()).wire(OwnedWire { drops: &DROPS })
            .qos(Qos::DEFAULT.with_depth(4).with_overflow(Overflow::DropNewest)).max_held(3).build().unwrap();
        let route = role.route;
        let [one, two, three, four, five, six] = frames(&memory, &topic, [1, 2, 3, 4, 5, 6]);
        let runtime = setup.enter_runtime().unwrap();
        let _role = role.activate(&runtime).unwrap();
        for bytes in [one, two, three] {
            push(route, bytes);
        }
        let first = route.try_receive().unwrap().unwrap();
        let second = route.try_receive().unwrap().unwrap();
        let third = route.try_receive().unwrap().unwrap();
        assert_eq!((**first.value.as_ref().unwrap(), **third.value.as_ref().unwrap()), (1, 3));
        assert_eq!(route.__held_for_test(), 3);
        {
            let _native = NativeScope::enter();
            assert!(context::inside_native_work());
            assert_eq!(route.try_receive().err(), Some(ReceiveError::InsideNativeWork));
            drop(first);
            drop(second);
            assert_eq!(DROPS.load(SeqCst), 0, "no destructor ran inside native work");
            assert_eq!(route.__held_for_test(), 3, "the ended leases stay charged");
            assert_eq!(route.__due_for_test(), 2);
        }
        assert!(!context::inside_native_work(), "the scope restored the context");
        assert_eq!(DROPS.load(SeqCst), 0, "ending the scope releases nothing");
        let _ = runtime.deliver_deferred_wakes();
        assert_eq!(DROPS.load(SeqCst), 0, "the explicit delivery is not a path of the route");
        assert_eq!(route.__held_for_test(), 3);
        drop(third);
        assert_eq!(DROPS.load(SeqCst), 3, "the third lease and both due leases, each once");
        assert_eq!((route.__held_for_test(), route.__due_for_test()), (0, 0));
        for bytes in [four, five, six] {
            push(route, bytes);
        }
        let again = [route.try_receive().unwrap().unwrap(), route.try_receive().unwrap().unwrap(),
            route.try_receive().unwrap().unwrap()];
        assert_eq!(again.iter().map(|lease| **lease.value.as_ref().unwrap()).sum::<u32>(), 15);
        drop(again);
        assert_eq!(DROPS.load(SeqCst), 6, "every slot reused and released once");
    }

    // [utest->req~ssr-heap-slot-types~3]
    // A lease ended in a native scope that then unwinds stays due; the scope
    // restores the context on unwind. The route's next take is the claimant:
    // it releases the due lease before it takes, so capacity comes back there.
    #[test]
    fn res1_kernel_a_lease_ended_in_an_unwinding_native_scope_is_released_by_the_next_take() {
        admitted();
        static REGION: StartupRegion<{ 1 << 19 }> = StartupRegion::new();
        static DROPS: AtomicU32 = AtomicU32::new(0);
        let memory = REGION.claim().unwrap();
        let topic = TestUri(1).get_resource_uri(0x8001);
        let setup = TransportSetup::lending_on(&memory, &CLOCK, PushLending).unwrap();
        let role = Subscriber::<Owned>::on(&setup, topic.clone()).wire(OwnedWire { drops: &DROPS })
            .qos(Qos::DEFAULT.with_depth(2).with_overflow(Overflow::DropNewest)).max_held(1).build().unwrap();
        let route = role.route;
        let [seven, eight] = frames(&memory, &topic, [7, 8]);
        let runtime = setup.enter_runtime().unwrap();
        let _role = role.activate(&runtime).unwrap();
        push(route, seven);
        push(route, eight);
        let lease = route.try_receive().unwrap().unwrap();
        let unwound = super::std::panic::catch_unwind(super::std::panic::AssertUnwindSafe(move || {
            let _native = NativeScope::enter();
            drop(lease);
            panic!("caller code inside native work unwinds");
        }));
        assert!(unwound.is_err());
        assert!(!context::inside_native_work(), "the scope restored the context on unwind");
        assert_eq!(DROPS.load(SeqCst), 0);
        assert_eq!((route.__held_for_test(), route.__due_for_test()), (1, 1), "due and still charged");
        let next = route.try_receive().unwrap().expect("the take released the due lease first");
        assert_eq!(**next.value.as_ref().unwrap(), 8);
        assert_eq!(DROPS.load(SeqCst), 1, "the due lease, once");
        drop(next);
        assert_eq!(DROPS.load(SeqCst), 2);
        assert_eq!((route.__held_for_test(), route.__due_for_test()), (0, 0));
        assert!(route.try_receive().unwrap().is_none());
    }
}
