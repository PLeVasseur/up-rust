// SPDX-License-Identifier: Apache-2.0
//! Static typed zero-copy routes and durable layout bindings.
//!
//! [`UTypedZeroCopyTransport`] is static-only (not `dyn`-compatible) so generic native types never
//! enter dynamic streamer traits. Applications bind a concrete route once through [`RouteBinding`]
//! and [`TypedRoute`], then reserve 64-byte-aligned [`TypedWrite`] slots with per-frame headers
//! (such as fresh UUIDv7 message IDs) without freezing a single message ID at route setup.

use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use up_core::platform::{Endian, NativeAbiDescriptor, PowerOfTwoAlign, TargetProfile, WordWidth};
use up_core::wire::{UNativeWire, inspect_checked, write_checked};

use crate::{
    AdmissionPath, BoxFuture, EncodingId, FilledLoan, InMemoryTransport, LoanRequest,
    PayloadSizing, RouteDirection, RouteHandle, RouteSetup, UAttributes, UCode, UMessageType,
    UStatus, UUri, UZeroCopyByteTransport, UpNativeLayout, WireFormatId, WriteLoan,
};

/// Host and deployment layout properties of one immutable native deployment agreement.
#[derive(Debug, PartialEq, Eq, Clone, Copy, Hash)]
#[must_use]
pub struct LayoutIdentity {
    /// Stable layout identifier.
    pub id: u32,
    /// Generation of this layout agreement.
    pub generation: u32,
    /// `true` for little-endian byte order, `false` for big-endian.
    pub little_endian: bool,
    /// Host pointer width in bits. Checked even for an untagged layout.
    pub pointer_width: u32,
    /// Nonzero deployment ABI tag. `None` agrees only with another untagged binding.
    pub native_abi: Option<u64>,
    /// Required byte extent.
    pub size: usize,
    /// Required alignment in bytes (power of two, at most 64).
    pub align: usize,
    /// Initialized prefix in bytes; must equal `size` for sealed native slots.
    pub initialized: usize,
}

impl LayoutIdentity {
    /// Reads the six layout constants from a [`UpNativeLayout`] declaration.
    pub const fn of<T: UpNativeLayout>() -> Self {
        Self {
            id: T::LAYOUT_ID,
            generation: T::GENERATION,
            little_endian: T::LITTLE_ENDIAN,
            pointer_width: usize::BITS,
            native_abi: None,
            size: T::SIZE,
            align: T::ALIGN,
            initialized: T::INITIALIZED,
        }
    }

    /// Adds the negotiated deployment ABI. A zero tag is rejected when preparing or binding a route.
    pub const fn with_native_abi(mut self, tag: u64) -> Self {
        self.native_abi = Some(tag);
        self
    }

    // The core declares type properties. The deployment tag is verified
    // separately against the live endpoint, and is never inferred from T.
    fn matches_type<T: UpNativeLayout>(self) -> bool {
        Self {
            native_abi: None,
            ..self
        } == Self::of::<T>()
    }

    fn checked(self) -> Result<u32, UStatus> {
        let narrow = |n| u32::try_from(n).map_err(|_| invalid());
        let descriptor = NativeAbiDescriptor {
            layout_id: self.id,
            generation: self.generation,
            size_bytes: narrow(self.size)?,
            initialized_bytes: narrow(self.initialized)?,
            align: PowerOfTwoAlign::new(narrow(self.align)?).ok_or_else(invalid)?,
            endian: Endian::from_little_endian(self.little_endian),
            width: match self.pointer_width {
                32 => WordWidth::Bits32,
                64 => WordWidth::Bits64,
                _ => return Err(invalid()),
            },
            native_abi: self.native_abi,
        };
        // Both transports require fixed-size slots aligned to 64 bytes. The live
        // setup or pool must independently provide that extent and alignment.
        let cap = PowerOfTwoAlign::new(64).ok_or_else(invalid)?;
        let extent = u64::from(descriptor.size_bytes);
        if !descriptor.admits_on(TargetProfile::HOST, extent, cap, cap) {
            return Err(invalid());
        }
        Ok(descriptor.size_bytes)
    }
}

fn invalid() -> UStatus {
    UStatus::fail(UCode::InvalidArgument, "native route or layout mismatch")
}

fn direction_refused() -> UStatus {
    UStatus::fail(
        UCode::FailedPrecondition,
        "route direction does not permit this operation",
    )
}

/// Durable, move-only binding of one prepared route to its admission path, sizing, wire format,
/// encoding, endpoints, and native layout identity.
///
/// The binding fixes the route contract without freezing a per-frame `UUID`: each frame sent or
/// received on the bound route carries its own validated [`UAttributes`] matching the route's
/// message type, source, sink, and encoding.
///
/// `RouteBinding` is neither `Copy` nor `Clone`, so a bound route cannot be duplicated quietly:
///
/// ```compile_fail,E0277
/// fn assert_clone<T: Clone>() {}
/// assert_clone::<up_rust::RouteBinding>();
/// ```
#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub struct RouteBinding {
    handle: RouteHandle,
    setup: RouteSetup,
    identity: Arc<BindingIdentity>,
}

// Share the immutable contract with the route directory, never a loan or guard.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BindingIdentity {
    format: WireFormatId,
    encoding: EncodingId,
    kind: UMessageType,
    source: UUri,
    sink: Option<UUri>,
    layout: LayoutIdentity,
}

impl RouteBinding {
    /// Validates and constructs a durable route binding for an already-prepared zero-copy route.
    ///
    /// `template` supplies the route's message kind, source, optional sink, and payload encoding;
    /// its message ID is validated as a uProtocol UUID but is not frozen for future frames.
    ///
    /// # Errors
    ///
    /// `INVALID_ARGUMENT` if `template` fails validation, its encoding disagrees with `encoding`,
    /// `layout` fails host/extent/alignment checks, or `setup` does not enforce 64-byte alignment
    /// and [`PayloadSizing::Fixed`] at `layout.size`.
    pub fn new(
        handle: RouteHandle,
        setup: RouteSetup,
        template: &UAttributes,
        format: WireFormatId,
        encoding: EncodingId,
        layout: LayoutIdentity,
    ) -> Result<Self, UStatus> {
        let (identity, size) = BindingIdentity::checked(template, format, encoding, layout)?;
        if setup.align() < 64
            || setup.sizing() != PayloadSizing::Fixed
            || setup.max_payload_len() != size
        {
            return Err(invalid());
        }
        Ok(Self {
            handle,
            setup,
            identity: Arc::new(identity),
        })
    }

    pub(crate) fn identity(&self) -> &BindingIdentity {
        &self.identity
    }

    /// Returns the issued transport route handle.
    pub fn handle(&self) -> RouteHandle {
        self.handle
    }

    /// Returns the immutable route admission parameters.
    pub fn setup(&self) -> RouteSetup {
        self.setup
    }

    /// Returns the fixed shared-memory admission path.
    pub fn admission(&self) -> AdmissionPath {
        self.setup.path()
    }

    /// Returns the permitted traffic direction.
    pub fn direction(&self) -> RouteDirection {
        self.setup.direction()
    }

    /// Returns the fixed payload sizing rule.
    pub fn sizing(&self) -> PayloadSizing {
        self.setup.sizing()
    }

    /// Returns the bound metadata wire format identifier.
    pub fn format(&self) -> WireFormatId {
        self.identity.format
    }

    /// Returns the bound payload encoding identifier.
    pub fn encoding(&self) -> EncodingId {
        self.identity.encoding
    }

    /// Returns the bound uProtocol message type.
    pub fn kind(&self) -> UMessageType {
        self.identity.kind
    }

    /// Borrows the bound source address.
    #[must_use = "borrows the bound source address"]
    pub fn source(&self) -> &UUri {
        &self.identity.source
    }

    /// Borrows the bound optional sink address.
    #[must_use]
    pub fn sink(&self) -> Option<&UUri> {
        self.identity.sink.as_ref()
    }

    /// Returns the negotiated native ABI tag, if required by this deployment.
    #[must_use]
    pub fn native_abi(&self) -> Option<u64> {
        self.identity.layout.native_abi
    }

    /// Returns the agreed native layout identity.
    pub fn layout(&self) -> LayoutIdentity {
        self.identity.layout
    }

    /// Returns `true` iff `header` is valid for a present payload and matches this route's bound
    /// message kind, source, sink, and encoding (while allowing per-frame message IDs and
    /// per-frame optional fields).
    #[must_use]
    pub fn matches_header(&self, header: &UAttributes) -> bool {
        self.identity.matches_header(header)
    }
}

impl BindingIdentity {
    fn checked(
        template: &UAttributes,
        format: WireFormatId,
        encoding: EncodingId,
        layout: LayoutIdentity,
    ) -> Result<(Self, u32), UStatus> {
        template.validate(true)?;
        if template.encoding() != Some(encoding) {
            return Err(invalid());
        }
        let size = layout.checked()?;
        let identity = Self {
            format,
            encoding,
            kind: template.kind(),
            source: template.source().clone(),
            sink: template.sink().cloned(),
            layout,
        };
        Ok((identity, size))
    }

    pub(crate) fn matches_header(&self, header: &UAttributes) -> bool {
        header.validate(true).is_ok()
            && header.kind() == self.kind
            && header.source() == &self.source
            && header.sink() == self.sink.as_ref()
            && header.encoding() == Some(self.encoding)
    }
}

/// Static typed zero-copy route over one [`UZeroCopyByteTransport`] and one durable
/// [`RouteBinding`].
///
/// Defaults to [`InMemoryTransport`] for in-process callers and tests, and works with any
/// [`UZeroCopyByteTransport`] through [`TypedRoute::try_from_binding`] without creating a second
/// custody ledger.
#[must_use]
pub struct TypedRoute<'a, B: UZeroCopyByteTransport + ?Sized = InMemoryTransport> {
    bus: crate::transport::PortRef<'a, B>,
    binding: Arc<RouteBinding>,
}

impl<B: UZeroCopyByteTransport + ?Sized> fmt::Debug for TypedRoute<'_, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TypedRoute").field(&self.binding).finish()
    }
}

impl<'a> TypedRoute<'a, InMemoryTransport> {
    /// Checks `template` and `layout`, prepares a bidirectional 64-byte-aligned fixed-extent loan
    /// route on `bus`, and returns the bound typed session.
    ///
    /// `template`'s `UUID` is validated but not frozen: callers pass a fresh per-frame header to
    /// [`UTypedZeroCopyTransport::loan_uninit`].
    ///
    /// # Errors
    ///
    /// `INVALID_ARGUMENT` if `template` or `layout` fails validation or `bus`'s pool cannot admit
    /// the fixed slot extent, or `RESOURCE_EXHAUSTED` if `bus` cannot allocate route state.
    pub fn prepare(
        bus: &'a InMemoryTransport,
        template: &UAttributes,
        format: WireFormatId,
        encoding: EncodingId,
        layout: LayoutIdentity,
    ) -> Result<Self, UStatus> {
        let (identity, size) = BindingIdentity::checked(template, format, encoding, layout)?;
        let setup = RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            64,
            size,
        )
        .map_err(UStatus::from_code)?
        .with_sizing(PayloadSizing::Fixed);
        let identity = Arc::new(identity);
        let handle = bus.prepare_route(setup, Some(Arc::clone(&identity)))?;
        let binding = RouteBinding {
            handle,
            setup,
            identity,
        };
        Ok(Self {
            bus: crate::transport::PortRef::Borrowed(bus),
            binding: Arc::new(binding),
        })
    }
}

impl<'a, B: UZeroCopyByteTransport + ?Sized> TypedRoute<'a, B> {
    /// Validates `binding` against `transport`'s live route state and wraps the pair.
    ///
    /// # Errors
    ///
    /// Any refusal from [`UZeroCopyByteTransport::validate_binding`], failing closed on unknown
    /// handles, stale generations, or mismatched format/layout/setup contracts.
    pub fn try_from_binding(transport: &'a B, binding: RouteBinding) -> Result<Self, UStatus> {
        transport
            .validate_binding(&binding)
            .map_err(UStatus::for_refusal)?;
        Ok(Self {
            bus: crate::transport::PortRef::Borrowed(transport),
            binding: Arc::new(binding),
        })
    }

    /// Borrows the durable route binding.
    #[must_use = "borrows the durable route binding"]
    pub fn binding(&self) -> &RouteBinding {
        &self.binding
    }

    /// Checks direction, wire format, layout identity, and codec identity, receives one loan,
    /// validates the frame header and 64-byte-aligned extent, decodes `T`, and returns the loan
    /// along with the frame's [`UAttributes`] (preserving its per-frame `UUID`).
    ///
    /// # Errors
    ///
    /// `FAILED_PRECONDITION` if the route does not allow receiving, `INVALID_ARGUMENT` if `format`,
    /// `T`'s layout, `wire`'s layout ID, the received frame header, or the slot extent/alignment
    /// mismatch the route contract, or any receive/decode/return refusal from the transport or
    /// codec.
    pub async fn inspect_frame<T: UpNativeLayout + Copy>(
        &self,
        format: WireFormatId,
        wire: &impl UNativeWire<Native = T>,
    ) -> Result<(UAttributes, T), UStatus> {
        let b = &self.binding;
        if !b.setup.direction().allows_receive() {
            return Err(direction_refused());
        }
        if b.identity.format != format
            || !b.identity.layout.matches_type::<T>()
            || wire.layout_id() != b.identity.layout.id
        {
            return Err(invalid());
        }
        self.bus.validate_binding(b).map_err(UStatus::for_refusal)?;
        let rx = self
            .bus
            .receive_loan(b.handle)
            .await
            .map_err(UStatus::for_refusal)?;
        let result = if !b.matches_header(rx.attributes()) || rx.payload_len() != Some(T::SIZE) {
            Err(invalid())
        } else {
            let attrs = rx.attributes().clone();
            rx.with_payload(|payload| {
                let image = payload.ok_or_else(invalid)?;
                if image.len() != T::SIZE || image.as_ptr().align_offset(64) != 0 {
                    return Err(invalid());
                }
                inspect_checked(wire, b.identity.layout.id, image)
                    .map_err(|code| UStatus::from_code(code).for_refusal())
            })
            .map_err(UStatus::for_refusal)
            .and_then(|decoded| decoded)
            .map(|value| (attrs, value))
        };
        match (result, rx.return_loan()) {
            (Ok(frame), Ok(())) => Ok(frame),
            (Ok(_), Err(err)) => Err(err.abandon()),
            // Preserve the primary validation/decode error while letting `err` drop and record
            // return debt via `defer_return_slot` if return was retryable.
            (Err(primary), _) => Err(primary),
        }
    }

    /// As [`TypedRoute::inspect_frame`], returning only the decoded native value.
    ///
    /// # Errors
    ///
    /// As [`TypedRoute::inspect_frame`].
    pub async fn inspect<T: UpNativeLayout + Copy>(
        &self,
        format: WireFormatId,
        wire: &impl UNativeWire<Native = T>,
    ) -> Result<T, UStatus> {
        self.inspect_frame(format, wire)
            .await
            .map(|(_, value)| value)
    }
}

/// Static-only typed zero-copy transmit capability.
///
/// This trait is intentionally not `dyn`-compatible so generic native types stay in application
/// code and never enter dynamic streamer traits:
///
/// ```compile_fail,E0038
/// fn dynamic(_: &dyn up_rust::UTypedZeroCopyTransport) {}
/// ```
pub trait UTypedZeroCopyTransport {
    /// Reserves a 64-byte-aligned transmit slot for a native `T` frame carrying `header`.
    ///
    /// `header` carries the per-frame identity (such as a fresh UUIDv7) and must match the route's
    /// bound kind, source, sink, and encoding. The returned [`TypedWrite`] outlives `header` and
    /// aborts the slot if dropped before a complete [`TypedWrite::write`] and
    /// [`FilledLoan::commit`].
    ///
    /// # Errors
    ///
    /// `FAILED_PRECONDITION` if the route cannot send, `INVALID_ARGUMENT` if `header` or `T`'s
    /// layout disagrees with the route binding, or `RESOURCE_EXHAUSTED` if no slot is free.
    fn loan_uninit<'a: 'h, 'h, T: UpNativeLayout>(
        &'a self,
        header: &'h UAttributes,
    ) -> BoxFuture<'h, Result<TypedWrite<'a, T>, UStatus>>;
}

impl<B: UZeroCopyByteTransport + ?Sized> UTypedZeroCopyTransport for TypedRoute<'_, B> {
    fn loan_uninit<'a: 'h, 'h, T: UpNativeLayout>(
        &'a self,
        header: &'h UAttributes,
    ) -> BoxFuture<'h, Result<TypedWrite<'a, T>, UStatus>> {
        Box::pin(async move {
            let b = &self.binding;
            if !b.setup.direction().allows_send() {
                return Err(direction_refused());
            }
            header.validate(true)?;
            if !b.identity.layout.matches_type::<T>() || !b.matches_header(header) {
                return Err(invalid());
            }
            self.bus.validate_binding(b).map_err(UStatus::for_refusal)?;
            let request = LoanRequest::new(b.handle, header, Some(T::SIZE))?;
            let loan = self
                .bus
                .reserve_loan(request)
                .await
                .map_err(UStatus::for_refusal)?;
            self.bus.validate_binding(b).map_err(UStatus::for_refusal)?;
            Ok(TypedWrite {
                loan,
                marker: PhantomData,
                _not_sync: PhantomData,
            })
        })
    }
}

/// An uncommitted, 64-byte-aligned typed zero-copy write slot.
///
/// There is no `commit` method before a complete successful [`write`](Self::write); dropping a
/// `TypedWrite` aborts and wipes the slot without publishing.
///
/// ```compile_fail,E0599
/// use up_rust::{TypedWrite, UpNativeLayout};
/// fn early<T: UpNativeLayout>(slot: TypedWrite<'_, T>) {
///     let _ = slot.commit();
/// }
/// ```
///
/// ```compile_fail,E0382
/// use up_rust::{TypedWrite, UpNativeLayout};
/// fn twice<T: UpNativeLayout>(slot: TypedWrite<'_, T>) {
///     slot.abort();
///     slot.abort();
/// }
/// ```
///
/// ```compile_fail,E0277
/// use up_rust::{TypedWrite, UpNativeLayout};
/// fn assert_clone<T: Clone>() {}
/// fn check<T: UpNativeLayout>() {
///     assert_clone::<TypedWrite<'static, T>>();
/// }
/// ```
#[must_use = "dropping a typed write aborts the reserved slot"]
pub struct TypedWrite<'a, T: UpNativeLayout> {
    loan: WriteLoan<'a>,
    marker: PhantomData<fn() -> T>,
    _not_sync: PhantomData<Cell<()>>,
}

impl<T: UpNativeLayout> fmt::Debug for TypedWrite<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedWrite")
            .field("loan", &self.loan)
            .field("layout_id", &T::LAYOUT_ID)
            .finish()
    }
}

impl<T: UpNativeLayout> PartialEq for TypedWrite<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        self.loan == other.loan
    }
}

impl<T: UpNativeLayout> Eq for TypedWrite<'_, T> {}

impl<'a, T: UpNativeLayout> TypedWrite<'a, T> {
    /// Writes `value` field-by-field into the zeroed 64-byte-aligned slot using `codec`.
    ///
    /// On any failure the uncommitted slot is aborted and wiped, never published.
    ///
    /// # Errors
    ///
    /// `INVALID_ARGUMENT` if `codec`'s layout ID disagrees with `T::LAYOUT_ID`, if the slot extent
    /// or 64-byte alignment fails verification, or if `codec` writes fewer or more than `T::SIZE`
    /// bytes; or any refusal returned by `codec` or the underlying transport.
    pub fn write(
        self,
        value: &T,
        codec: &impl UNativeWire<Native = T>,
    ) -> Result<FilledLoan<'a>, UStatus> {
        if codec.layout_id() != T::LAYOUT_ID {
            return Err(invalid());
        }
        self.loan
            .fill(|slot| {
                if slot.len() != T::SIZE || slot.as_ptr().align_offset(64) != 0 {
                    return Err(invalid());
                }
                // `WriteLoan::fill` already guarantees `slot` is zeroed before invoking the writer.
                let used = write_checked(codec, value, slot)
                    .map_err(|code| UStatus::from_code(code).for_refusal())?;
                if used != T::SIZE {
                    return Err(invalid());
                }
                Ok(used)
            })
            .map_err(|err| err.abandon().into_status())
    }

    /// Aborts the uncommitted slot and returns its credit without publishing.
    pub fn abort(self) {
        self.loan.abort();
    }
}

impl TypedRoute<'static, InMemoryTransport> {
    /// Prepare a route owned by a shared in-memory transport.
    /// # Errors
    /// As [`TypedRoute::prepare`].
    pub fn prepare_shared(
        bus: Arc<InMemoryTransport>,
        template: &UAttributes,
        format: WireFormatId,
        encoding: EncodingId,
        layout: LayoutIdentity,
    ) -> Result<Self, UStatus> {
        let binding = TypedRoute::prepare(&bus, template, format, encoding, layout)?.binding;
        Ok(Self {
            bus: crate::transport::PortRef::Shared(bus),
            binding,
        })
    }
}
impl<B: UZeroCopyByteTransport + 'static> TypedRoute<'static, B> {
    /// Bind a live route to its shared issuer.
    /// # Errors
    /// A stale or incompatible route.
    pub fn try_from_shared(bus: Arc<B>, binding: RouteBinding) -> Result<Self, UStatus> {
        bus.validate_binding(&binding)
            .map_err(UStatus::for_refusal)?;
        Ok(Self {
            bus: crate::transport::PortRef::Shared(bus),
            binding: Arc::new(binding),
        })
    }
    /// Reserve and revalidate a typed slot without borrowing the route.
    #[must_use = "the request must be polled to run"]
    pub fn loan_uninit_owned<T: UpNativeLayout + 'static>(
        &self,
        header: UAttributes,
    ) -> BoxFuture<'static, Result<TypedWrite<'static, T>, UStatus>> {
        let crate::transport::PortRef::Shared(port) = &self.bus else {
            return Box::pin(async { Err(UCode::FailedPrecondition.into()) });
        };
        let owner = port.clone();
        let binding = self.binding.clone();
        Box::pin(async move {
            let route = TypedRoute {
                bus: crate::transport::PortRef::Shared(owner.clone()),
                binding,
            };
            let grant = route.loan_uninit::<T>(&header).await?;
            Ok(TypedWrite {
                loan: grant.loan.share(owner)?,
                marker: PhantomData,
                _not_sync: PhantomData,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_extent_obeys_the_target_object_limit_before_allocation() {
        let boundary = 1_usize << 31;
        let layout = LayoutIdentity {
            id: 1,
            generation: 1,
            little_endian: cfg!(target_endian = "little"),
            pointer_width: usize::BITS,
            native_abi: Some(7),
            size: 64,
            align: 64,
            initialized: 64,
        };
        for size in [
            boundary - 64,
            boundary,
            boundary + 64,
            u32::MAX as usize - 63,
        ] {
            let candidate = LayoutIdentity {
                size,
                initialized: size,
                ..layout
            };
            assert_eq!(candidate.checked().is_ok(), size <= isize::MAX as usize);
        }
        #[cfg(target_pointer_width = "64")]
        for size in [
            1_usize << 32,
            (1_usize << 32) + 64,
            isize::MAX as usize - 63,
        ] {
            assert!(
                LayoutIdentity {
                    size,
                    initialized: size,
                    ..layout
                }
                .checked()
                .is_err()
            );
            assert!(
                LayoutIdentity {
                    initialized: size,
                    ..layout
                }
                .checked()
                .is_err()
            );
            assert!(
                LayoutIdentity {
                    align: size,
                    ..layout
                }
                .checked()
                .is_err()
            );
        }
    }
}
