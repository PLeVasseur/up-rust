/********************************************************************************
 * Copyright (c) 2026 Contributors to the Eclipse Foundation
 *
 * See the NOTICE file(s) distributed with this work for additional
 * information regarding copyright ownership.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Apache License Version 2.0 which is available at
 * https://www.apache.org/licenses/LICENSE-2.0
 *
 * SPDX-License-Identifier: Apache-2.0
 ********************************************************************************/

//! R5-01 (RES-1): the execution-context facility from an integrator's side.
//!
//! This binary is its own process, so it can install a custom backend before
//! any native route exists. It checks installation (one governing backend,
//! idempotent for the same descriptor, a different one refused without
//! replacement, native setup using the installed backend instead of the
//! built-in one), and then the SDK's behavior on every answer a safe custom
//! backend can give: honest, no cell, no visit, two visits, one cell shared by
//! every thread. A dishonest backend can only make the SDK defer, refuse or
//! run work at the wrong time; every case must still complete with ownership
//! intact, which the serialized calls and native sends here exercise.

// Auto-discovered: gated on the features the native routes need.
#![cfg(all(
    feature = "test-util",
    feature = "zero-copy-transport",
    feature = "native-identity"
))]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use up_rust::startup::LEAKED_HEAP_REGIONS;
use up_rust::test_util::lending::LendingBus;
use up_rust::test_util::wires::{DoorState, DoorWire};
use up_rust::two_mode::*;
use up_rust::{
    NativeProfile, NativeProfileAgreement, PayloadEncoding, StablePayloadExt, StaticUriProvider,
    UEntityId, UUri,
};
use up_rust_core::platform::context::{
    install_execution_contexts, installed_execution_contexts, ContextBackend, ContextCell,
    ContextFacility, ContextInstallError, ContextScope, ExecutionContexts,
};

const TTL: Duration = Duration::from_secs(3600);
const METHOD: u16 = 0x0001;

// ------------------------------------------------------- the backend

const HONEST: usize = 0;
/// Visits with no cell: the context's state is unknown.
const ABSENT: usize = 1;
/// Never calls `visit`.
const SILENT: usize = 2;
/// Visits twice: first with a fresh cell, then with the real one.
const TWICE: usize = 3;
/// Hands every thread the same cell.
const SHARED: usize = 4;

static MODE: AtomicUsize = AtomicUsize::new(HONEST);
static VISITS: AtomicUsize = AtomicUsize::new(0);
static SHARED_CELL: ContextCell = ContextCell::new();

thread_local! {
    static CELL: ContextCell = const { ContextCell::new() };
}

const DESCRIPTOR: ContextBackend =
    ContextBackend::new("test/thread-local", 1, ContextScope::OsThread);

/// A thread-local backend whose answers the test can make dishonest.
struct TestContexts;

impl ExecutionContexts for TestContexts {
    fn backend(&self) -> ContextBackend {
        DESCRIPTOR
    }

    fn with_current(&self, visit: &mut dyn FnMut(Option<&ContextCell>)) {
        VISITS.fetch_add(1, Ordering::Relaxed);
        match MODE.load(Ordering::Relaxed) {
            HONEST => CELL.with(|cell| visit(Some(cell))),
            ABSENT => visit(None),
            SILENT => {}
            TWICE => {
                let fresh = ContextCell::new();
                visit(Some(&fresh));
                CELL.with(|cell| visit(Some(cell)));
            }
            _ => visit(Some(&SHARED_CELL)),
        }
    }
}

static FACILITY: ContextFacility = ContextFacility::new(&TestContexts);

struct Other;

impl ExecutionContexts for Other {
    fn backend(&self) -> ContextBackend {
        ContextBackend::new("test/other", 1, ContextScope::Provider("other"))
    }

    fn with_current(&self, visit: &mut dyn FnMut(Option<&ContextCell>)) {
        visit(None);
    }
}

static OTHER: ContextFacility = ContextFacility::new(&Other);

// ------------------------------------------------------- the world

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, up_rust::StablePayload, up_rust::StablePayloadInit,
)]
#[repr(C)]
#[stable_payload(type_name = "uprotocol.test.ContextDoor")]
struct NativeDoor {
    id: u32,
    open: u32,
}

fn native_agreement() -> &'static NativeAgreement {
    let profile = NativeProfile::new(
        "execution-contexts",
        1,
        PayloadEncoding::private_use(0xF77B),
        [NativeDoor::native_representation()],
    )
    .expect("profile");
    let agreement = NativeProfileAgreement::new(std::sync::Arc::new(profile.clone()), &profile)
        .expect("agreement");
    native_agreement_table(&agreement)
}

fn entity(authority: &str, type_id: u16) -> StaticUriProvider {
    StaticUriProvider::for_entity(authority, UEntityId::first_instance(type_id), 1).expect("uri")
}

fn caller(type_id: u16) -> UUri {
    entity("door", type_id).get_source_uri()
}

fn memory() -> StartupMemory {
    StartupMemory::from_source(&LEAKED_HEAP_REGIONS, 64 * 1024).expect("memory")
}

struct World {
    publisher: Publisher<NativeDoor, InPlace>,
    subscriber: Subscriber<NativeDoor, InPlace>,
    client: RpcClient<DoorState, DoorState>,
    server: RpcServer<DoorState, DoorState>,
}

fn world() -> World {
    let bus = LendingBus::new();
    let a = TransportSetup::lending_in(&memory(), bus.participant(1)).expect("setup");
    let b = TransportSetup::lending_in(&memory(), bus.participant(2)).expect("setup");
    let publisher = Publisher::<NativeDoor>::on(&a, &entity("door", 8), 0x8002_u16)
        .wire(NativeWire::new(native_agreement()))
        .build()
        .expect("a native publisher");
    let client = RpcClient::<DoorState, DoorState>::on(
        &a,
        &entity("door", 1),
        entity("door", 2).get_resource_uri(METHOD),
    )
    .wire(DoorWire)
    .max_in_flight(2)
    .ttl(TTL)
    .build()
    .expect("a serialized client");
    let subscriber = Subscriber::<NativeDoor>::on(&b, entity("door", 8).get_resource_uri(0x8002))
        .wire(NativeWire::new(native_agreement()))
        .build()
        .expect("a native subscriber");
    let server = RpcServer::<DoorState, DoorState>::on(&b, &entity("door", 2), METHOD)
        .wire(DoorWire)
        .clients(std::slice::from_ref(&caller(1)))
        .build()
        .expect("a serialized server");
    let a_runtime = a.enter_runtime().expect("runtime");
    let b_runtime = b.enter_runtime().expect("runtime");
    World {
        publisher: publisher.activate(&a_runtime).expect("activate"),
        subscriber: subscriber.activate(&b_runtime).expect("activate"),
        client: client.activate(&a_runtime).expect("activate"),
        server: server.activate(&b_runtime).expect("activate"),
    }
}

/// A native send whose fill tries a serialized invoke; returns what the
/// nested invoke did. The sample is drained, so sends never back up.
fn invoke_inside_a_native_send(world: &World, id: u32) -> Result<(), CallError> {
    let mut nested = None;
    world
        .publisher
        .publish_in_place(|init| {
            nested = Some(world.client.invoke(&DoorState { id, open: 0 }).map(drop));
            init.into_initializer().id(id).open(0).finish()
        })
        .expect("the native send");
    while world.subscriber.try_recv().expect("receive").is_some() {}
    nested.expect("the fill ran")
}

/// A whole serialized round trip outside native work.
fn round_trip(world: &World, id: u32) -> Result<DoorState, CallError> {
    let mut call = world.client.invoke(&DoorState { id, open: 0 })?;
    let request = world
        .server
        .try_recv()
        .expect("receive")
        .expect("the request");
    request
        .respond(&DoorState {
            id: id + 100,
            open: 1,
        })
        .expect("respond");
    let response = call.try_response()?.map(|reply| *reply);
    Ok(response.expect("the response"))
}

/// Serves any request an earlier step sent, so later calls start clean.
fn drain_server(world: &World) {
    while let Some(request) = world.server.try_recv().expect("receive") {
        drop(request);
    }
}

// ------------------------------------------------------- the test

/// One test, so that installation happens first in this process.
#[test]
fn an_installed_backend_governs_and_every_backend_answer_keeps_ownership_intact() {
    assert_eq!(
        installed_execution_contexts(),
        None,
        "nothing governs before installation"
    );
    assert_eq!(install_execution_contexts(&FACILITY), Ok(()));
    assert_eq!(installed_execution_contexts(), Some(DESCRIPTOR));
    assert_eq!(
        install_execution_contexts(&FACILITY),
        Ok(()),
        "installing it again is a no-op"
    );
    assert_eq!(
        install_execution_contexts(&OTHER),
        Err(ContextInstallError::Conflict {
            installed: DESCRIPTOR
        }),
        "a different backend is refused"
    );
    let world = world();
    assert_eq!(
        installed_execution_contexts(),
        Some(DESCRIPTOR),
        "native setup used the installed backend, not the built-in one"
    );

    // Honest: the nested serialized invoke is refused by name, and the same
    // invoke outside native work completes.
    let visits = VISITS.load(Ordering::Relaxed);
    assert_eq!(
        invoke_inside_a_native_send(&world, 1),
        Err(CallError::InsideNativeWork)
    );
    assert!(
        VISITS.load(Ordering::Relaxed) > visits,
        "the SDK consulted the backend"
    );
    assert_eq!(round_trip(&world, 2), Ok(DoorState { id: 102, open: 1 }));

    // No cell, or no visit at all: the state is unknown, treated as inside.
    // Conservative everywhere, so the same invoke is refused outside too; the
    // SDK stays usable once the backend answers again.
    for mode in [ABSENT, SILENT] {
        MODE.store(mode, Ordering::Relaxed);
        assert_eq!(
            invoke_inside_a_native_send(&world, 3),
            Err(CallError::InsideNativeWork)
        );
        assert_eq!(
            round_trip(&world, 4),
            Err(CallError::InsideNativeWork),
            "mode {mode}"
        );
        MODE.store(HONEST, Ordering::Relaxed);
        assert_eq!(
            round_trip(&world, 5),
            Ok(DoorState { id: 105, open: 1 }),
            "mode {mode}"
        );
    }

    // Two visits: only the first is used, here a fresh cell the SDK never
    // sees again. The backend misleads the SDK into running the nested invoke
    // inside native work: wrong timing, ownership intact.
    MODE.store(TWICE, Ordering::Relaxed);
    assert_eq!(
        invoke_inside_a_native_send(&world, 6),
        Ok(()),
        "the misled SDK ran it"
    );
    MODE.store(HONEST, Ordering::Relaxed);
    drain_server(&world);
    assert_eq!(round_trip(&world, 7), Ok(DoorState { id: 107, open: 1 }));

    // One cell for every thread: a native send suspended on another thread
    // makes this thread's invoke look nested. Coupling, not unsafety; it ends
    // with that send.
    MODE.store(SHARED, Ordering::Relaxed);
    std::thread::scope(|scope| {
        let (entered, entered_seen) = mpsc::channel::<()>();
        let (release, released) = mpsc::channel::<()>();
        let publisher = &world.publisher;
        let sender = scope.spawn(move || {
            publisher
                .publish_in_place(|init| {
                    let _ = entered.send(());
                    let _ = released.recv_timeout(Duration::from_secs(20));
                    init.into_initializer().id(9).open(0).finish()
                })
                .is_ok()
        });
        entered_seen
            .recv_timeout(Duration::from_secs(20))
            .expect("the other thread's native send entered its fill");
        assert_eq!(
            world.client.invoke(&DoorState { id: 8, open: 0 }).map(drop),
            Err(CallError::InsideNativeWork),
            "the shared cell couples this thread to the other's native send"
        );
        let _ = release.send(());
        assert!(
            sender.join().expect("the sender thread"),
            "the other native send completed"
        );
    });
    while world.subscriber.try_recv().expect("receive").is_some() {}
    assert_eq!(
        round_trip(&world, 10),
        Ok(DoorState { id: 110, open: 1 }),
        "the shared cell was restored"
    );
    MODE.store(HONEST, Ordering::Relaxed);
    assert_eq!(round_trip(&world, 11), Ok(DoorState { id: 111, open: 1 }));
    assert_eq!(
        installed_execution_contexts(),
        Some(DESCRIPTOR),
        "never replaced"
    );
}
