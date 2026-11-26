// Copyright (c) 2026 Contributors to the Eclipse Foundation
// SPDX-License-Identifier: Apache-2.0
//! Permanent decoded storage with explicit ownership of each initialized value.

use super::error::RouteName;
use super::inbound::TypedWire;
use super::report::{DecodedValues, RouteAllocation, ValueGuarantees, WireHeap};
use super::StartupError;
use crate::wire::RuntimeHeap;
use crate::{
    memory::StartupMemory,
    wire::{StartupSlot, Wire, WireError},
};
use core::{
    cell::UnsafeCell,
    marker::PhantomData,
    mem::{self, MaybeUninit},
    ptr::NonNull,
};

use crate::platform::atomic::{AtomicBool, Ordering};

/// Setup's decision, made before it creates any decoded value, about how a
/// route owns values of `T` and which requested value guarantees hold
/// (`req~ssr-heap-slot-types~2`). Only [`admit_values`] creates one, and
/// [`initialize`] requires it, so no route seeds values before that decision.
///
/// This is a behavioral admission and report. No memory-safety argument relies
/// on it: `DecodedSlot` stays sound for any `T`, including a destructor that
/// panics, waits or frees heap, and for any declaration a wire supplies.
pub(crate) struct AdmittedValues<T: 'static> {
    values: DecodedValues,
    requested: ValueGuarantees,
    // Each wire's decode class, name and own placed declaration, in wire order.
    wires: &'static [WireHeap],
    _type: PhantomData<fn() -> T>,
}

impl<T: 'static> AdmittedValues<T> {
    /// What the route report shows for these values.
    pub(crate) fn allocation(&self) -> RouteAllocation {
        RouteAllocation::decode(self.wires, self.values, self.requested)
    }

    /// Storage-mechanics tests only: seeds values without an admission
    /// decision. The value class is still the real one for `T`.
    #[cfg(test)]
    pub(crate) fn unchecked_for_storage_tests() -> Self {
        let values = if mem::needs_drop::<T>() {
            DecodedValues::WithDropGlue
        } else {
            DecodedValues::WithoutDropGlue
        };
        Self {
            values,
            requested: ValueGuarantees::NONE,
            wires: &[],
            _type: PhantomData,
        }
    }
}

/// The most wires one route decodes through: the role's wire and its
/// `also_wire`s.
pub(crate) const MAX_ROUTE_WIRES: usize = 8;

/// Setup's decision about a route's decoded values, made before the route
/// takes its wire: how the route owns values of `T`, each wire's placed cleanup
/// declaration in wire order, and the value guarantees that were checked.
pub(crate) struct ValueDecision<T: 'static> {
    values: DecodedValues,
    requested: ValueGuarantees,
    declarations: [Option<&'static crate::wire::CleanupDeclaration>; MAX_ROUTE_WIRES],
    count: usize,
    /// An in-place route's wires, for its report: each one's decode class and
    /// name, in wire order (PAIR-03). Such a route decodes nothing, so `count`
    /// is zero and no declaration is read; empty on a decoding route.
    in_place: [(RuntimeHeap, &'static str); MAX_ROUTE_WIRES],
    in_place_count: usize,
    _type: PhantomData<fn() -> T>,
}

/// Decides, before any value of `T` exists and before the route takes its
/// wire, how a route owns the values it decodes through `wires`, and refuses by
/// name only what the route cannot honestly admit (PAIR-05: the refusal comes
/// before anything is taken, so the caller can return its input untouched).
///
/// - No decoding wire (`encoded` false, a native route): the route owns no
///   decoded value.
/// - Ordinary serialized use admits any `T`, including owning `String`, `Vec`
///   or nested values. Each value is destroyed exactly once by the transition
///   that ends it; its effects are those the wires declare, and admission
///   claims nothing about panic, waiting or allocation failure.
/// - A native or mixed route admits only a `T` without drop glue, a sufficient
///   restriction for the native rule (`req~ssr-heap-none~3`): the SDK cannot
///   establish what an arbitrary destructor does. This is not a claim that
///   drop glue uses heap.
/// - For a `T` with drop glue, each wire's optional
///   [`CleanupDeclaration`](crate::wire::CleanupDeclaration) is read once and
///   placed for the report; one naming another type or wire is refused.
/// - Each `requested` guarantee must be
///   [`Established`](super::report::GuaranteeState::Established) at value
///   scope, from a checked fact; a declaration never suffices.
///
/// Order, by branch (N3-01). `NativeValueNeedsDrop` comes first and consumes
/// nothing. `CleanupDeclarationInvalid` is checked per wire, in wire order, as
/// each declaration is read and placed, so it can stop partway with the
/// earlier wires' declarations retained in startup memory.
/// `ValueGuaranteeRefused` follows every declaration. No branch creates or
/// destroys a decoded value, and none runs after the route's wire is placed or
/// its binding prepared: the caller decides before taking either.
///
/// Caller code run here: each wire's `cleanup_declaration`, only for a `T`
/// with drop glue, and a custom `RegionSource` if placing a declaration grows
/// startup memory. Either may panic; that unwinds before anything is taken.
pub(crate) fn decide_values<'w, T: 'static>(
    memory: &StartupMemory,
    wires: impl Iterator<Item = (&'w crate::wire::WireInfo, Option<&'w dyn Wire<T>>)>,
    encoded: bool,
    native_payload: bool,
    requested: ValueGuarantees,
    name: impl Fn() -> RouteName,
) -> Result<ValueDecision<T>, StartupError> {
    let value_type = core::any::type_name::<T>();
    let mut values = if !encoded {
        DecodedValues::NotOwned
    } else if mem::needs_drop::<T>() {
        DecodedValues::WithDropGlue
    } else {
        DecodedValues::WithoutDropGlue
    };
    if values == DecodedValues::WithDropGlue && native_payload {
        return Err(StartupError::NativeValueNeedsDrop {
            route: name(),
            value_type,
        });
    }
    let mut declarations = [None; MAX_ROUTE_WIRES];
    let mut count = 0_usize;
    let mut heaps: [RuntimeHeap; MAX_ROUTE_WIRES] = [RuntimeHeap::None; MAX_ROUTE_WIRES];
    let mut in_place = [(RuntimeHeap::None, ""); MAX_ROUTE_WIRES];
    let mut in_place_count = 0_usize;
    if !encoded {
        // An in-place route decodes nothing, but each of its wires is still a
        // contributor that the route's report lists (PAIR-03).
        for (info, _) in wires {
            let Some(slot) = in_place.get_mut(in_place_count) else {
                return Err(StartupError::InvalidConfig(
                    "more than 8 wires on one route",
                ));
            };
            *slot = (info.decode_heap(), info.name);
            in_place_count += 1;
        }
    } else {
        for (info, wire) in wires {
            let (Some(slot), Some(heap_slot)) = (declarations.get_mut(count), heaps.get_mut(count))
            else {
                return Err(StartupError::InvalidConfig(
                    "more than 8 wires on one route",
                ));
            };
            *heap_slot = info.decode_heap();
            if values == DecodedValues::WithDropGlue {
                if let Some(declaration) = wire.and_then(|wire| wire.cleanup_declaration()) {
                    let invalid = |reason| StartupError::CleanupDeclarationInvalid {
                        route: name(),
                        value_type,
                        wire: info.name,
                        reason,
                    };
                    if !declaration.covers::<T>() {
                        return Err(invalid("it names a different decoded type"));
                    }
                    if declaration.wire != info.wire_id {
                        return Err(invalid("it names a different wire"));
                    }
                    // CleanupDeclaration has no drop glue, so `place` compiles
                    // and a refusal destroys it without effect.
                    *slot = Some(&*memory.place(declaration)?);
                }
            }
            count += 1;
        }
    }
    if count == 0 {
        // A route with no decoding wire owns no decoded value.
        values = DecodedValues::NotOwned;
    }
    let facts = super::report::ValueFacts::of(
        values,
        heaps
            .iter()
            .zip(&declarations)
            .take(count)
            .map(|(heap, declaration)| (*heap, declaration.map(|declaration| declaration.release))),
    );
    for guarantee in requested.iter() {
        let state = facts.state(guarantee);
        if !matches!(state, super::report::GuaranteeState::Established(_)) {
            return Err(StartupError::ValueGuaranteeRefused {
                route: name(),
                value_type,
                guarantee,
                state,
            });
        }
    }
    Ok(ValueDecision {
        values,
        requested,
        declarations,
        count,
        in_place,
        in_place_count,
        _type: PhantomData,
    })
}

/// Places the route report's wire list for a decision `decide_values` made:
/// each decoding wire's decode class, name, placed declaration and declared
/// decode policy (read once here, caller code), or, on an in-place route, each
/// wire's decode class and name with no declaration or policy. Runs after the
/// route's wire is placed; refuses only a wire list that differs from the
/// decided one, or exhausted startup memory. Creates no decoded value.
pub(crate) fn place_values<T: 'static>(
    memory: &StartupMemory,
    wires: &[TypedWire<T>],
    decision: ValueDecision<T>,
) -> Result<AdmittedValues<T>, StartupError> {
    if wires.len() != decision.count {
        return Err(StartupError::InvalidConfig(
            "value admission covered a different wire list",
        ));
    }
    let in_place = decision
        .in_place
        .get(..decision.in_place_count)
        .unwrap_or(&[]);
    let list: &'static [WireHeap] = if !wires.is_empty() {
        let mut list = memory.fixed_vec::<WireHeap>(wires.len())?;
        for (typed, declaration) in wires.iter().zip(decision.declarations.iter()) {
            let policy = typed
                .wire
                .resource_policy(super::report::WireDirection::Decode);
            list.push(
                WireHeap::declared(typed.info.decode_heap(), typed.info.name, *declaration)
                    .with_policy(policy),
            )?;
        }
        list.into_static_slice()
    } else if !in_place.is_empty() {
        // An in-place wire reaches no `Wire<T>` here, so it states no policy.
        let mut list = memory.fixed_vec::<WireHeap>(in_place.len())?;
        for &(heap, name) in in_place {
            list.push(WireHeap::new(heap, name))?;
        }
        list.into_static_slice()
    } else {
        &[]
    };
    Ok(AdmittedValues {
        values: decision.values,
        requested: decision.requested,
        wires: list,
        _type: PhantomData,
    })
}

/// [`decide_values`] then [`place_values`] over already placed wires, for
/// tests that decide and place at one point.
#[cfg(test)]
pub(crate) fn admit_values<T: 'static>(
    memory: &StartupMemory,
    wires: &[TypedWire<T>],
    native_payload: bool,
    requested: ValueGuarantees,
    name: impl Fn() -> RouteName,
) -> Result<AdmittedValues<T>, StartupError> {
    let decision = decide_values::<T>(
        memory,
        wires.iter().map(|typed| (&typed.info, Some(typed.wire))),
        !wires.is_empty(),
        native_payload,
        requested,
        name,
    )?;
    place_values(memory, wires, decision)
}

/// Only the owning route/table's unique slot obligation permits access.
/// There is no safe value accessor and no automatic destructor for these handles.
pub(crate) struct DecodedSlot<T: 'static> {
    // Safety invariant: nonnull, aligned storage for one T in a permanent typed
    // allocation. Its extent is distinct from other nonzero-size slot extents.
    // ZST elements may have equal addresses but remain distinct logical slots.
    value: NonNull<T>,
    // Safety invariant: true implies a valid owned T at value. False forbids
    // typed reads and destruction; it may cover vacant, leaked, or in-progress
    // initialization/destruction storage. Mutation requires the slot's exclusive
    // unpublished/releasing obligation; published leases only read true slots.
    initialized: UnsafeCell<bool>,
    // Safety invariant: true exactly while the receive route that owns this
    // slot holds, in its release-due state, the RX-owner obligation for this
    // slot's index that a `Received` lease gave up inside native work (R5-01):
    // the index is then owned by no lease, queue or producer, its frame, value
    // and held credit are still charged, and no borrow of it survives. Set only
    // under that lease's obligation; the one swap that reads it true takes the
    // obligation over. False on every other slot, including every call slot.
    release_due: AtomicBool,
}

impl<T: 'static> DecodedSlot<T> {
    /// Hands the lease's RX-owner obligation for this slot's index to the
    /// route's release-due state, for a later claimant outside native work.
    ///
    /// # Safety
    /// Caller must own the sole live `Received` obligation for this slot's
    /// index, with every borrow derived from it ended, and must not use the
    /// index again: this consumes the obligation. It must not be marked already.
    pub(crate) unsafe fn mark_release_due(&self) {
        // Release: every access the lease made to this slot (and those ordered
        // before them) happens before the claimant's Acquire swap, which then
        // owns the slot. Maintains the field invariant: set under the obligation.
        self.release_due.store(true, Ordering::Release);
    }

    /// Takes over a release-due obligation, if this slot holds one.
    ///
    /// # Safety-usable invariant
    /// Returns true at most once per mark: the AcqRel swap transfers the marked
    /// RX-owner obligation for this slot's index to exactly one caller, after
    /// every access of the lease that gave it up. False transfers nothing.
    pub(crate) fn claim_release_due(&self) -> bool {
        self.release_due.load(Ordering::Relaxed) && self.release_due.swap(false, Ordering::AcqRel)
    }

    /// Initializes vacant storage through the existing exact-slot capability.
    ///
    /// # Safety
    /// Caller must own this slot exclusively, with no existing value borrow,
    /// throughout the call and the entire lifetime of the returned mutable
    /// reference. Exclude every other read, decode, initialization, destruction,
    /// publication and slot return for that interval, including callback reentry.
    ///
    /// Success returns this slot's valid T and sets initialized=true. An
    /// initializer error/unwind does not publish a T or set the flag; a safe
    /// initializer that writes then unwinds may leak that value. A previously
    /// initialized T remains valid when no initializer is called.
    #[expect(
        clippy::mut_from_ref,
        reason = "The unsafe caller contract requires exclusive slot ownership for the full returned borrow, including reentry"
    )]
    pub(crate) unsafe fn get_or_init(&self, wire: &dyn Wire<T>) -> Result<&mut T, WireError> {
        // SAFETY: exclusive slot ownership covers the flag and typed storage
        // through the returned borrow. NonNull/typed allocation establish
        // alignment and the full extent, including ZST. MaybeUninit<T> has T's
        // size/alignment and permits the vacant/in-progress byte state.
        unsafe {
            if !*self.initialized.get() {
                let slot = &mut *self.value.as_ptr().cast::<MaybeUninit<T>>();
                let ready = wire.init_slot(StartupSlot::new(slot));
                let value = ready.into_value();
                if !core::ptr::eq(value, self.value.as_ptr()) {
                    return Err(WireError::Malformed(
                        "initializer returned a different slot",
                    ));
                }
                // Ready::into_value's exact-location postcondition, checked
                // against this pointer, proves initialized T independently of
                // safe Wire semantics. The initialization borrow ends here.
                *self.initialized.get() = true;
            }
            // initialized=true and the caller's continuing exclusive obligation
            // permit this &mut T for precisely the caller-governed borrow.
            Ok(&mut *self.value.as_ptr())
        }
    }

    /// # Safety
    /// Caller must hold this slot's live published/reply read obligation for
    /// the entire returned borrow. Exclude flag/value mutation, clear, reuse,
    /// and slot return throughout. This does not extend the owner's lifetime.
    /// Returns Some only for initialized storage; None creates no T reference.
    pub(crate) unsafe fn get(&self) -> Option<&T> {
        // SAFETY: the read obligation excludes flag/value mutation and keeps
        // the typed extent live. True is the private validity invariant; false
        // is checked before creating any reference to possibly vacant bytes.
        unsafe {
            if *self.initialized.get() {
                Some(&*self.value.as_ptr())
            } else {
                None
            }
        }
    }

    /// Destroys owned resources while retaining the slot's permanent backing.
    ///
    /// # Safety
    /// Caller must exclusively own this index after all value borrows end.
    /// Withhold the index from acquisition/publication throughout destruction,
    /// including reentry. On unwind it must not return the index to the pool.
    /// On normal return a drop-bearing value is vacant; no-drop T remains valid
    /// and reusable without a runtime initializer. No backing storage is freed.
    pub(crate) unsafe fn clear(&self) {
        // SAFETY: the unique releasing obligation excludes all views and other
        // flag accesses. Clearing the flag precedes arbitrary T::drop, so even
        // an unwind cannot authorize a second drop. The caller withholds this
        // index until the destructor completes; reentry cannot acquire it.
        unsafe {
            if mem::needs_drop::<T>() && *self.initialized.get() {
                *self.initialized.get() = false;
                core::ptr::drop_in_place(self.value.as_ptr());
            }
        }
    }
}

/// Owns completed setup seeds until the containing route is fully installed.
/// This guard is kept inside a prepared-owner wrapper that exposes no usable
/// route/table until it consumes the guard. Forgetting the wrapper only leaks.
pub(crate) struct InitialValues<T: 'static> {
    // Safety invariant: this guard is the sole cleanup owner for these slot
    // values, and no runtime/read/producer obligation is reachable for them.
    // Their containing unpublished wrapper may inspect reports, never values.
    slots: &'static [DecodedSlot<T>],
}

impl<T: 'static> InitialValues<T> {
    /// # Safety-usable invariant
    /// Returns the exact permanent handles owned by this guard, without granting
    /// value access or transferring cleanup. All value methods remain unsafe.
    /// The containing prepared owner retains this guard until installation ends.
    pub(crate) fn slots(&self) -> &'static [DecodedSlot<T>] {
        self.slots
    }

    /// # Safety-usable invariant
    /// Consumes the only setup cleanup obligation without destroying any value.
    /// After this call, the installed route/table's slot protocol is the only
    /// owner that may destroy values. Calling this early can leak, not duplicate
    /// cleanup or expose a safe value reference.
    pub(crate) fn commit(self) {
        mem::forget(self);
    }
}

impl<T: 'static> Drop for InitialValues<T> {
    fn drop(&mut self) {
        for slot in self.slots {
            // SAFETY: this guard's unpublished-owner invariant excludes every
            // runtime/view obligation. A completed initializer sets the flag;
            // clear ignores vacant/in-progress storage and clears before Drop.
            // An unwinding destructor can leak remaining seeds, never drop any
            // twice or publish their backing. No pool index is returned here.
            unsafe { slot.clear() };
        }
    }
}

/// # Safety-usable invariant
/// Success returns sole cleanup ownership of exactly count initialized values
/// in disjoint permanent typed slots. The guard must stay inside a prepared
/// owner until that owner is installed. Completed seeds are cleaned on normal
/// error; an unwinding initializer/destructor may leak but cannot double-drop.
/// Count zero is empty. Typed storage preserves nonnull alignment for ZSTs.
#[cfg(test)]
pub(crate) fn initialize<T: Send + Sync + 'static>(
    memory: &StartupMemory,
    wire: &'static dyn Wire<T>,
    count: usize,
    // Seeding needs setup's prior admission decision for `T`.
    admitted: &AdmittedValues<T>,
) -> Result<InitialValues<T>, StartupError> {
    initialize_noting(memory, wire, count, admitted, &core::cell::Cell::new(false))
}

/// As [`initialize`], setting `seeded` once the first value exists, so a
/// refusal can report that it destroyed seeded values (PAIR-05). A behavioural
/// record only: no memory-safety argument reads it.
pub(crate) fn initialize_noting<T: Send + Sync + 'static>(
    memory: &StartupMemory,
    wire: &'static dyn Wire<T>,
    count: usize,
    admitted: &AdmittedValues<T>,
    seeded: &core::cell::Cell<bool>,
) -> Result<InitialValues<T>, StartupError> {
    // An admission that covered no decoding wire did not decide how this
    // route owns values: refuse seeding before creating any value.
    if count != 0 && mem::needs_drop::<T>() && admitted.values == DecodedValues::NotOwned {
        return Err(StartupError::InvalidConfig(
            "a seeding wire was not covered by the route's value admission",
        ));
    }
    let storage = memory.slice::<T>(count)?;
    let mut handles = memory.fixed_vec::<DecodedSlot<T>>(count)?;
    for cell in storage.iter_mut() {
        handles.push(DecodedSlot {
            value: NonNull::from(cell).cast(),
            initialized: UnsafeCell::new(false),
            release_due: AtomicBool::new(false),
        })?;
    }
    // No element reference is used again after its raw handle is recorded.
    // StartupMemory owns permanent backing; this guard owns only the values.
    let guard = InitialValues {
        slots: handles.into_static_slice(),
    };
    for slot in guard.slots {
        // SAFETY: initialize owns every typed element and no owner/view has
        // escaped. iter_mut supplied disjoint elements (including logical ZST
        // slots); this temporary T borrow ends before any next initializer.
        unsafe { slot.get_or_init(wire) }
            .map_err(|_| StartupError::InvalidConfig("wire slot initialization mismatch"))?;
        seeded.set(true);
    }
    Ok(guard)
}

#[cfg(test)]
#[path = "decoded_tests.rs"]
mod tests;
