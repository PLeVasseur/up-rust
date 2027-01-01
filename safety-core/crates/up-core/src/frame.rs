// SPDX-License-Identifier: Apache-2.0
//! Frame metadata and the route vocabulary shared by the synchronous transport
//! cores ([`crate::transport`]) and the hosted `qm/` SDK.
//!
//! # Verification
//! - **Formal spec (`v0.12.0`):** `UPProtocol.Spec.Transport.ZeroCopy`,
//!   `UPProtocol.Spec.Transport.Routes`
//! - **Proof bridge:** `UpCoreTransport.Frame` (`for_len_spec`,
//!   `frame_copy_from_raw_ref_spec`, `write_slot_spec`, `record_written_spec`,
//!   `describes_spec`)
//! - **Bare-metal ELF probes:** `elf:audit_wire_and_frame`,
//!   `elf:audit_ecu_rpc_and_profiles`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, move-only
//!   credential-owning [`FrameMeta`] with private invariants and `60 B` `Copy`
//!   [`RxHeader`].
//!
//! | Type | Purpose |
//! |---|---|
//! | [`FrameMeta`] | The header, payload length and wire format of one frame. It is never written into the payload. |
//! | [`RouteSetup`] | What a route needs, admitted once when the route is prepared. |
//! | [`RouteSpec`] | Borrowed `(source, sink, format)` descriptor for zero-copy route admission. |
//! | [`RxHeader`] | `60 B` `Copy` scalar header summary with typed TTL expiry checks. |
//! | [`RouteHandle`] | The name of a prepared route. |
//! | [`TransportOrigin`] | Which transport instance issued a handle or a token. |
//! | [`DrainMark`] | The point at which a drain began. |
//!
//! A frame is described before its payload exists, so that a shared-memory
//! transport can place the payload when it loans the slot:
//!
//! ```
//! use up_core::{
//!     EncodingId, FrameMeta, TopicAddress, UAttributesRef, UStatusCode, UUri, WireFormatId, UUID,
//! };
//!
//! let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
//! let topic: UUri = "/10AB/1/1/8001".parse()?;
//! let mut header = UAttributesRef::publish(id, TopicAddress::new(&topic)?)?;
//! header.encoding = Some(EncodingId(1));
//!
//! let frame = FrameMeta::<64, 128>::for_len(&header, Some(1500), WireFormatId(2))?;
//! assert_eq!(frame.payload_len(), Some(1500));
//! // A payload needs an encoding, and an encoding needs a payload.
//! assert!(FrameMeta::<64, 128>::for_len(&header, None, WireFormatId(2)).is_err());
//! # Ok::<(), UStatusCode>(())
//! ```

use crate::attributes::{BudgetExceeded, EncodingId, UAttributes, UAttributesRef, UMessageType};
use crate::status::{UCode, UStatusCode};
use crate::time::{evaluate_expiry, DurationMs, EpochMs, ExpiryStatus, TtlMs};
use crate::uri::UUri;
use crate::uuid::UUID;
use crate::wire::WireCodec;

/// Largest payload length that a frame can describe.
const MAX_FRAME_LEN: usize = 0xFFFF_FFFF;

/// Largest alignment that a route can ask for: one 4 KiB page.
const MAX_ROUTE_ALIGN: u32 = 4096;

/// The format of a frame's bytes. The core only compares it and never branches
/// on its value; wire crates assign the numbers.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialOrd, Ord))]
pub struct WireFormatId(pub u16);

impl PartialEq for WireFormatId {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for WireFormatId {}

/// The metadata of one frame: an owned header, the payload length and the wire
/// format.
///
/// # Stack Budget
///
/// Inline size is `size_of::<UAttributes<TOKEN_CAP, TRACE_CAP>>() + 12` bytes
/// (bounded by [`crate::profiles::max_frame_meta_bytes`]: `<= 384 B` for
/// `profiles::compact::FrameMeta`, `<= 1,024 B` for `profiles::ecu::FrameMeta`,
/// `<= 2,560 B` for `profiles::standard::FrameMeta`). Prefer [`Self::empty_raw`]
/// + [`Self::copy_from_raw_ref`] on constrained stacks.
///
/// The fields are private, so two facts always hold: `None` means an absent
/// payload and `Some(0)` a present empty one, and the header has an encoding
/// exactly when there is a payload.
///
/// It owns potentially sensitive token bytes inline with explicit capacity
/// bounds (or via [`crate::profiles`]). Borrow the frame or move it into the
/// next custody boundary.
///
/// ```compile_fail,E0277
/// fn duplicable<T: Clone>() {}
/// duplicable::<up_core::profiles::ecu::FrameMeta>();
/// ```
///
/// ```compile_fail,E0382
/// fn duplicate(frame: up_core::profiles::ecu::FrameMeta) -> [up_core::profiles::ecu::FrameMeta; 2] {
///     [frame, frame]
/// }
/// ```
#[must_use]
#[cfg_attr(not(charon), derive(Debug))]
pub struct FrameMeta<const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    attributes: UAttributes<TOKEN_CAP, TRACE_CAP>,
    payload_len: Option<u32>,
    format: WireFormatId,
}

/// The described length, once it fits 32 bits and agrees with the encoding.
const fn checked_len(
    payload_len: Option<usize>,
    encoded: bool,
) -> Result<Option<u32>, UStatusCode> {
    match payload_len {
        Some(len) => match crate::platform::usize_to_u32(len) {
            None => Err(UStatusCode::from_code(UCode::OutOfRange)),
            Some(len_u32) => {
                if encoded {
                    Ok(Some(len_u32))
                } else {
                    Err(UStatusCode::from_code(UCode::InvalidArgument))
                }
            }
        },
        None => {
            if encoded {
                Err(UStatusCode::from_code(UCode::InvalidArgument))
            } else {
                Ok(None)
            }
        }
    }
}

/// Borrowed endpoint and wire-format descriptor for route preparation (`<= 24 B`, `Copy`).
///
/// Allows preparing a route without allocating an owned [`FrameMeta`] or a throwaway UUID.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq))]
pub struct RouteSpec<'a> {
    /// Concrete source endpoint address.
    pub source: &'a UUri,
    /// Optional destination or authority-restriction address.
    pub sink: Option<&'a UUri>,
    /// Wire format bound to the route.
    pub format: WireFormatId,
}

impl<'a> RouteSpec<'a> {
    /// Describe a route from its source, optional sink, and wire format.
    #[must_use = "use the route descriptor"]
    pub const fn new(source: &'a UUri, sink: Option<&'a UUri>, format: WireFormatId) -> Self {
        Self {
            source,
            sink,
            format,
        }
    }

    /// Convert this descriptor into a borrowed [`FrameMetaRef`] with absent payload.
    #[must_use = "pass the borrowed metadata to route preparation"]
    pub const fn as_frame_meta_ref(self) -> FrameMetaRef<'a> {
        FrameMetaRef {
            attributes: UAttributesRef {
                source: Some(self.source),
                sink: self.sink,
                ..UAttributesRef::empty()
            },
            payload_len: None,
            format: self.format,
        }
    }
}

const RX_FLAG_ID: u8 = 1;
const RX_FLAG_PERMISSION: u8 = 2;
const RX_FLAG_REQUEST_ID: u8 = 4;
const RX_FLAG_COMMSTATUS: u8 = 8;
const RX_FLAG_ENCODING: u8 = 16;
const RX_FLAG_PAYLOAD: u8 = 32;

/// Compact `Copy` per-frame received header summary (`60 B`, zero lifetimes, zero const generics).
///
/// Captures all scalar header fields needed for expiration checks and RPC replies
/// without borrowing the transport or copying multi-KiB token/traceparent buffers onto the stack.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(PartialEq, Eq))]
pub struct RxHeader {
    id: UUID,
    request_id: UUID,
    priority: i32,
    ttl: u32,
    permission_level: u32,
    commstatus: UStatusCode,
    payload_len: u32,
    encoding: EncodingId,
    format: WireFormatId,
    kind: Option<UMessageType>,
    flags: u8,
}

const fn pack_rx_header(
    core: (Option<UMessageType>, Option<UUID>, i32, u32, Option<u32>),
    reply: (
        Option<UUID>,
        Option<UStatusCode>,
        Option<EncodingId>,
        Option<u32>,
        WireFormatId,
    ),
) -> RxHeader {
    let (id, f_id) = match core.1 {
        Some(v) => (v, RX_FLAG_ID),
        None => (UUID::from_words(0, 0), 0),
    };
    let (permission_level, f_perm) = match core.4 {
        Some(v) => (v, RX_FLAG_PERMISSION),
        None => (0, 0),
    };
    let (request_id, f_req) = match reply.0 {
        Some(v) => (v, RX_FLAG_REQUEST_ID),
        None => (UUID::from_words(0, 0), 0),
    };
    let (commstatus, f_cs) = match reply.1 {
        Some(v) => (v, RX_FLAG_COMMSTATUS),
        None => (UStatusCode::OK, 0),
    };
    let (encoding, f_enc) = match reply.2 {
        Some(v) => (v, RX_FLAG_ENCODING),
        None => (EncodingId(0), 0),
    };
    let (payload_len, f_len) = match reply.3 {
        Some(v) => (v, RX_FLAG_PAYLOAD),
        None => (0, 0),
    };
    RxHeader {
        id,
        request_id,
        priority: core.2,
        ttl: core.3,
        permission_level,
        commstatus,
        payload_len,
        encoding,
        format: reply.4,
        kind: core.0,
        flags: f_id | f_perm | f_req | f_cs | f_enc | f_len,
    }
}

impl RxHeader {
    /// All-zero empty received header summary, suitable for `.bss` static placement.
    pub const EMPTY: Self = Self {
        id: UUID::from_words(0, 0),
        request_id: UUID::from_words(0, 0),
        priority: 0,
        ttl: 0,
        permission_level: 0,
        commstatus: UStatusCode::OK,
        payload_len: 0,
        encoding: EncodingId(0),
        format: WireFormatId(0),
        kind: None,
        flags: 0,
    };

    /// Project a compact [`RxHeader`] from a borrowed [`FrameMetaRef`].
    pub const fn from_meta_ref(metadata: &FrameMetaRef<'_>) -> Self {
        let a = metadata.attributes();
        pack_rx_header(
            (a.kind, a.id, a.priority, a.ttl, a.permission_level),
            (
                a.request_id,
                a.commstatus,
                a.encoding,
                metadata.payload_len(),
                metadata.wire_format(),
            ),
        )
    }

    /// Project a compact [`RxHeader`] from an owned [`FrameMeta`].
    pub fn from_meta<const TOKEN_CAP: usize, const TRACE_CAP: usize>(
        metadata: &FrameMeta<TOKEN_CAP, TRACE_CAP>,
    ) -> Self {
        let a = metadata.attributes();
        pack_rx_header(
            (
                a.kind(),
                a.id(),
                a.priority(),
                a.ttl(),
                a.permission_level(),
            ),
            (
                a.request_id(),
                a.commstatus(),
                a.encoding(),
                metadata.payload_len(),
                metadata.wire_format(),
            ),
        )
    }

    /// Message type (`None` if unset).
    #[must_use]
    pub const fn kind(self) -> Option<UMessageType> {
        self.kind
    }

    /// Message identifier, if present.
    #[must_use]
    pub const fn id(self) -> Option<UUID> {
        if (self.flags & RX_FLAG_ID) != 0 {
            Some(self.id)
        } else {
            None
        }
    }

    /// Open priority number.
    #[must_use]
    pub const fn priority(self) -> i32 {
        self.priority
    }

    /// Time to live in milliseconds (`0` denotes absent).
    #[must_use]
    pub const fn ttl(self) -> u32 {
        self.ttl
    }

    /// Validated positive time to live, or `None` when `ttl == 0`.
    #[must_use]
    pub const fn ttl_ms(self) -> Option<TtlMs> {
        TtlMs::new(self.ttl)
    }

    /// Permission level, if present.
    #[must_use]
    pub const fn permission_level(self) -> Option<u32> {
        if (self.flags & RX_FLAG_PERMISSION) != 0 {
            Some(self.permission_level)
        } else {
            None
        }
    }

    /// Correlation identifier, if present.
    #[must_use]
    pub const fn request_id(self) -> Option<UUID> {
        if (self.flags & RX_FLAG_REQUEST_ID) != 0 {
            Some(self.request_id)
        } else {
            None
        }
    }

    /// Communication status, if present.
    #[must_use]
    pub const fn commstatus(self) -> Option<UStatusCode> {
        if (self.flags & RX_FLAG_COMMSTATUS) != 0 {
            Some(self.commstatus)
        } else {
            None
        }
    }

    /// Payload encoding identifier, if present.
    #[must_use]
    pub const fn encoding(self) -> Option<EncodingId> {
        if (self.flags & RX_FLAG_ENCODING) != 0 {
            Some(self.encoding)
        } else {
            None
        }
    }

    /// Payload length in bytes (`None` for an absent payload).
    #[must_use]
    pub const fn payload_len(self) -> Option<u32> {
        if (self.flags & RX_FLAG_PAYLOAD) != 0 {
            Some(self.payload_len)
        } else {
            None
        }
    }

    /// Wire format identifier bound to the frame.
    pub const fn wire_format(self) -> WireFormatId {
        self.format
    }

    /// Fail-closed 3-state TTL evaluation at `now`.
    ///
    /// Returns [`ExpiryStatus::Unbounded`] when `ttl == 0`, and fails closed
    /// with [`ExpiryStatus::Expired`] whenever `ttl > 0` and `id` is missing
    /// or not a valid uProtocol UUIDv7.
    pub const fn expiry_status_at(self, now: EpochMs) -> ExpiryStatus {
        evaluate_expiry(self.id(), self.ttl, now)
    }

    /// Whether the frame has a positive TTL and has expired at `now`.
    ///
    /// Fails closed (`true`) when `ttl > 0` and `id` is absent or non-UUIDv7.
    #[must_use]
    pub const fn is_expired_at(self, now: EpochMs) -> bool {
        self.expiry_status_at(now).is_expired()
    }

    /// Remaining duration until the inclusive deadline at `now`, or `None` if
    /// unbounded or expired.
    #[must_use]
    pub const fn remaining_ttl_at(self, now: EpochMs) -> Option<DurationMs> {
        self.expiry_status_at(now).remaining()
    }
}

/// Capacity-erased borrowed metadata of one frame: a borrowed header, payload
/// length, and wire format (`<= 128` B on 64-bit, `100` B on 32-bit).
///
/// Always pass `&FrameMetaRef<'_>` across trait and helper boundaries so callers
/// pay only a pointer copy (`4`–`8` B) and never materialize multi-KiB owned
/// [`FrameMeta`] values on the stack.
///
/// Enforces the same body-shape invariant as [`FrameMeta`]: `None` is an absent
/// payload, `Some(0)` is a present empty payload, and `attributes.encoding` is
/// present iff `payload_len` is `Some`.
#[must_use]
pub struct FrameMetaRef<'a> {
    attributes: UAttributesRef<'a>,
    payload_len: Option<u32>,
    format: WireFormatId,
}

fn len_describes(payload_len: Option<u32>, payload: Option<&[u8]>) -> bool {
    match (payload_len, payload) {
        (None, None) => true,
        (Some(len), Some(bytes)) => bytes.len() <= MAX_FRAME_LEN && len as usize == bytes.len(),
        _ => false,
    }
}

impl<'a> FrameMetaRef<'a> {
    /// Describe a frame from a borrowed header and payload length without allocating
    /// owned token or traceparent storage.
    ///
    /// # Errors
    ///
    /// * [`UCode::OutOfRange`]: `payload_len` exceeds `u32::MAX`.
    /// * [`UCode::InvalidArgument`]: payload presence disagrees with `header.encoding`.
    #[must_use = "handle a frame that cannot be described"]
    pub fn for_len(
        header: &UAttributesRef<'a>,
        payload_len: Option<usize>,
        format: WireFormatId,
    ) -> Result<Self, UStatusCode> {
        let checked = match checked_len(payload_len, header.encoding.is_some()) {
            Ok(len) => len,
            Err(refusal) => return Err(refusal),
        };
        Ok(FrameMetaRef {
            attributes: header.clone(),
            payload_len: checked,
            format,
        })
    }

    /// Describe a frame whose payload slice is at hand without copying credentials.
    ///
    /// # Errors
    ///
    /// As [`FrameMetaRef::for_len`].
    #[must_use = "handle a frame that cannot be described"]
    pub fn describe(
        header: &UAttributesRef<'a>,
        payload: Option<&[u8]>,
        format: WireFormatId,
    ) -> Result<Self, UStatusCode> {
        match payload {
            Some(bytes) => FrameMetaRef::for_len(header, Some(bytes.len()), format),
            None => FrameMetaRef::for_len(header, None, format),
        }
    }

    /// The borrowed header of the frame.
    #[must_use = "borrows the header without side effects"]
    pub const fn attributes(&self) -> &UAttributesRef<'a> {
        &self.attributes
    }

    /// The payload length in bytes, or `None` for an absent payload.
    #[must_use]
    pub const fn payload_len(&self) -> Option<u32> {
        self.payload_len
    }

    /// The format of the frame's bytes.
    #[must_use = "the wire format"]
    pub const fn wire_format(&self) -> WireFormatId {
        self.format
    }

    /// Whether `payload` has the described presence and length.
    #[must_use]
    pub fn describes(&self, payload: Option<&[u8]>) -> bool {
        len_describes(self.payload_len, payload)
    }

    /// Check the actual payload presence and all default header rules before submission.
    ///
    /// # Errors
    ///
    /// Every header refusal maps to [`UCode::InvalidArgument`].
    #[must_use = "handle a refused header before reserving or writing"]
    pub fn validate_for_send(&self) -> Result<(), UStatusCode> {
        match self.attributes.validate(self.payload_len.is_some()) {
            Ok(()) => Ok(()),
            Err(_) => Err(UStatusCode::from_code(UCode::InvalidArgument)),
        }
    }
}

impl Clone for FrameMetaRef<'_> {
    fn clone(&self) -> Self {
        FrameMetaRef {
            attributes: self.attributes.clone(),
            payload_len: self.payload_len,
            format: self.format,
        }
    }
}

/// Equal headers, lengths and formats. Not constant-time, because the header may hold a token.
impl PartialEq for FrameMetaRef<'_> {
    fn eq(&self, other: &Self) -> bool {
        crate::attributes::same_u32(self.payload_len, other.payload_len)
            && self.format == other.format
            && self.attributes == other.attributes
    }
}

impl Eq for FrameMetaRef<'_> {}

impl<'a, const TOKEN_CAP: usize, const TRACE_CAP: usize> From<&'a FrameMeta<TOKEN_CAP, TRACE_CAP>>
    for FrameMetaRef<'a>
{
    fn from(metadata: &'a FrameMeta<TOKEN_CAP, TRACE_CAP>) -> Self {
        metadata.as_frame_ref()
    }
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> FrameMeta<TOKEN_CAP, TRACE_CAP> {
    /// Target-independent upper bound on [`Self`] storage size in bytes.
    pub const MAX_FRAME_META_BYTES: usize =
        crate::profiles::max_frame_meta_bytes(TOKEN_CAP, TRACE_CAP);

    /// Whether [`Self`] fits within the `512` B by-value stack safety threshold.
    pub const STACK_SAFE_BY_VALUE: bool =
        Self::MAX_FRAME_META_BYTES <= crate::profiles::STACK_VALUE_LIMIT;

    /// All-zero empty raw frame matching [`Self::empty_raw`], suitable for `.bss` static placement.
    pub const EMPTY: Self = Self::empty_raw();

    /// An empty raw frame destination with an empty header, absent payload, and format `0`.
    ///
    /// Initialize storage once, then populate it in place with
    /// [`Self::init_validated`] or [`Self::copy_from_raw_ref`].
    #[must_use = "an empty frame destination"]
    pub const fn empty_raw() -> Self {
        Self {
            attributes: UAttributes::empty_raw(),
            payload_len: None,
            format: WireFormatId(0),
        }
    }

    /// Validate body shape, default send rules, and text capacities, and only
    /// then overwrite `self` in place.
    ///
    /// On any refusal `self` is unchanged and zero rejected credential bytes
    /// are copied into destination storage.
    ///
    /// # Errors
    ///
    /// * [`UCode::OutOfRange`]: `payload_len` exceeds 32 bits.
    /// * [`UCode::InvalidArgument`]: payload presence disagrees with `encoding`,
    ///   or [`UAttributesRef::validate`] rejects `header`.
    /// * [`UCode::ResourceExhausted`]: the token or traceparent exceeds this
    ///   profile's capacity.
    #[must_use = "handle a frame that cannot be described or validated"]
    pub fn init_validated(
        &mut self,
        header: &UAttributesRef<'_>,
        payload_len: Option<usize>,
        format: WireFormatId,
    ) -> Result<(), UStatusCode> {
        let checked = match checked_len(payload_len, header.encoding.is_some()) {
            Ok(len) => len,
            Err(refusal) => return Err(refusal),
        };
        match header.validate(checked.is_some()) {
            Ok(()) => {}
            Err(_) => return Err(UStatusCode::from_code(UCode::InvalidArgument)),
        }
        match self.attributes.copy_from_raw_ref(header) {
            Ok(()) => {
                self.payload_len = checked;
                self.format = format;
                Ok(())
            }
            Err(_) => Err(UStatusCode::from_code(UCode::ResourceExhausted)),
        }
    }

    /// Overwrite this frame in place from a borrowed header, payload length and
    /// wire format after checking body shape and text capacities.
    ///
    /// # Errors
    ///
    /// The same check order as [`Self::for_len`]. On refusal `self` is unchanged.
    #[must_use = "handle a frame that cannot be described"]
    pub fn copy_from_raw_ref(
        &mut self,
        header: &UAttributesRef<'_>,
        payload_len: Option<usize>,
        format: WireFormatId,
    ) -> Result<(), UStatusCode> {
        let checked = match checked_len(payload_len, header.encoding.is_some()) {
            Ok(len) => len,
            Err(refusal) => return Err(refusal),
        };
        match self.attributes.copy_from_raw_ref(header) {
            Ok(()) => {
                self.payload_len = checked;
                self.format = format;
                Ok(())
            }
            Err(_) => Err(UStatusCode::from_code(UCode::ResourceExhausted)),
        }
    }

    /// Describe a frame whose payload is not written yet. `None` is an absent
    /// payload and `Some(0)` a present empty one.
    ///
    /// This is structural storage. Call [`Self::validate_for_send`] for admission.
    ///
    /// # Errors
    ///
    /// The first of these that applies:
    ///
    /// * [`UCode::OutOfRange`]: the length needs more than 32 bits.
    /// * [`UCode::InvalidArgument`]: a payload without an encoding, or an
    ///   encoding without a payload.
    /// * [`UCode::ResourceExhausted`]: the token or traceparent does not fit
    ///   its capacity. Nothing is shortened.
    #[must_use = "handle a frame that cannot be described"]
    pub fn for_len(
        header: &UAttributesRef<'_>,
        payload_len: Option<usize>,
        format: WireFormatId,
    ) -> Result<Self, UStatusCode> {
        let payload_len = match checked_len(payload_len, header.encoding.is_some()) {
            Ok(len) => len,
            Err(refusal) => return Err(refusal),
        };
        match UAttributes::from_ref(header) {
            Ok(owned) => Ok(FrameMeta {
                attributes: owned,
                payload_len,
                format,
            }),
            Err(_) => Err(UStatusCode::from_code(UCode::ResourceExhausted)),
        }
    }

    /// Check the body shape before moving the header into [`Self::from_attributes`].
    /// A refusal leaves the header available to the caller.
    ///
    /// # Errors
    ///
    /// Returns [`UCode::OutOfRange`] on length overflow, then
    /// [`UCode::InvalidArgument`] if presence disagrees with encoding.
    #[must_use = "check the body before moving the header"]
    pub fn check_attributes_len(
        header: &UAttributes<TOKEN_CAP, TRACE_CAP>,
        payload_len: Option<usize>,
    ) -> Result<(), UStatusCode> {
        match checked_len(payload_len, header.encoding().is_some()) {
            Ok(_) => Ok(()),
            Err(code) => Err(code),
        }
    }

    /// Borrow this frame as a capacity-erased [`FrameMetaRef`].
    #[must_use = "borrows the frame metadata without side effects"]
    pub fn as_frame_ref(&self) -> FrameMetaRef<'_> {
        FrameMetaRef {
            attributes: self.attributes.as_attributes_ref(),
            payload_len: self.payload_len,
            format: self.format,
        }
    }

    /// Overwrite this frame in place from a capacity-erased [`FrameMetaRef`] after
    /// preflighting text capacities (`O(1)` stack).
    ///
    /// # Errors
    ///
    /// [`BudgetExceeded`] if `src`'s token or traceparent exceeds `(TOKEN_CAP, TRACE_CAP)`.
    /// On refusal `self` is unchanged.
    #[must_use = "handle metadata exceeding destination profile capacity"]
    pub fn copy_from_meta_ref(&mut self, src: &FrameMetaRef<'_>) -> Result<(), BudgetExceeded> {
        match self.attributes.copy_from_ref_budget(&src.attributes) {
            Ok(()) => {
                self.payload_len = src.payload_len;
                self.format = src.format;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Copy any source capacity profile's frame metadata into `self` in place (`O(1)` stack).
    ///
    /// # Errors
    ///
    /// [`BudgetExceeded`] if `src`'s active token or traceparent exceeds this
    /// profile's capacity. On refusal `self` is unchanged.
    #[must_use = "handle metadata exceeding destination profile capacity"]
    pub fn copy_from_profile<const SRC_T: usize, const SRC_R: usize>(
        &mut self,
        src: &FrameMeta<SRC_T, SRC_R>,
    ) -> Result<(), BudgetExceeded> {
        self.copy_from_meta_ref(&src.as_frame_ref())
    }

    /// Infallibly widen a compile-time-proven narrower profile's frame metadata into `self` in place.
    ///
    /// Compiles only when [`crate::profiles::Custom<SRC_T, SRC_R>`] implements
    /// [`crate::profiles::WidensTo`] for [`crate::profiles::Custom<TOKEN_CAP, TRACE_CAP>`].
    pub fn widen_from<const SRC_T: usize, const SRC_R: usize>(
        &mut self,
        src: &FrameMeta<SRC_T, SRC_R>,
    ) where
        crate::profiles::Custom<SRC_T, SRC_R>:
            crate::profiles::WidensTo<crate::profiles::Custom<TOKEN_CAP, TRACE_CAP>>,
    {
        let _ = self.copy_from_profile(src);
    }

    /// Overwrite the target slot field-wise from a preflighted [`FrameMetaRef`]
    /// and mark it present.
    pub(crate) fn write_slot_ref(src: &FrameMetaRef<'_>, dst: &mut Self, present: &mut bool) {
        *present = true;
        let _ = dst.copy_from_meta_ref(src);
    }

    /// Clear inline header storage in place before retiring or discarding a frame.
    pub fn clear(&mut self) {
        self.attributes.clear();
        self.payload_len = None;
        self.format = WireFormatId(0);
    }

    /// Decode serialized header `bytes` directly into `self` in `O(1)` stack
    /// while preserving `FrameMeta`'s coupled encoding/payload-presence invariant.
    ///
    /// Unlike raw mutable header access, this method cannot break
    /// `self.attributes().encoding().is_some() == self.payload_len().is_some()`:
    /// if `payload_len` exceeds 32 bits, `self` is unchanged; if `codec.decode_into`
    /// fails or the decoded header's encoding presence disagrees with `payload_len`,
    /// `self` is cleared in place (zeroing any partially decoded token bytes).
    ///
    /// # Errors
    ///
    /// * [`UCode::OutOfRange`]: `payload_len` exceeds 32 bits (`self` unchanged).
    /// * Codec refusal (normalizing a raw [`UCode::Ok`] refusal to
    ///   [`UCode::Internal`]): decoding failed (`self` cleared).
    /// * [`UCode::InvalidArgument`]: decoded `encoding` presence disagrees with
    ///   `payload_len` (`self` cleared).
    #[must_use = "handle a refused in-place header decode"]
    pub fn decode_attributes_into<W>(
        &mut self,
        codec: &W,
        bytes: &[u8],
        payload_len: Option<usize>,
    ) -> Result<(), UStatusCode>
    where
        W: WireCodec<Message = UAttributes<TOKEN_CAP, TRACE_CAP>>,
    {
        let over_limit = match payload_len {
            Some(len) => len > MAX_FRAME_LEN,
            None => false,
        };
        if over_limit {
            return Err(UStatusCode::from_code(UCode::OutOfRange));
        }
        match codec.decode_into(bytes, &mut self.attributes) {
            Ok(()) => {}
            Err(refusal) => {
                self.clear();
                let status = if refusal.is_ok() {
                    UStatusCode::INTERNAL
                } else {
                    refusal
                };
                return Err(status);
            }
        }
        match checked_len(payload_len, self.attributes.encoding().is_some()) {
            Ok(checked) => {
                self.payload_len = checked;
                self.format = codec.wire_format();
                Ok(())
            }
            Err(refusal) => {
                self.clear();
                Err(refusal)
            }
        }
    }

    /// Check the actual payload presence and all default header rules before
    /// submission. For the precise cause use [`UAttributes::validate`].
    ///
    /// # Errors
    ///
    /// Every header refusal maps to [`UCode::InvalidArgument`].
    #[must_use = "handle a refused header before reserving or writing"]
    pub fn validate_for_send(&self) -> Result<(), UStatusCode> {
        match self.attributes().validate(self.payload_len().is_some()) {
            Ok(()) => Ok(()),
            Err(_) => Err(UStatusCode::from_code(UCode::InvalidArgument)),
        }
    }

    /// Describe a frame from an owned header, for example one that a metadata
    /// codec has just decoded. The header is moved, not copied. On refusal the
    /// consumed header is cleared in place before returning.
    ///
    /// # Errors
    ///
    /// As [`FrameMeta::for_len`], except that nothing can be too long.
    #[must_use = "handle a frame that cannot be described"]
    pub fn from_attributes(
        mut header: UAttributes<TOKEN_CAP, TRACE_CAP>,
        payload_len: Option<usize>,
        format: WireFormatId,
    ) -> Result<Self, UStatusCode> {
        match checked_len(payload_len, header.encoding().is_some()) {
            Ok(payload_len) => Ok(FrameMeta {
                attributes: header,
                payload_len,
                format,
            }),
            Err(refusal) => {
                header.clear();
                Err(refusal)
            }
        }
    }

    /// Describe a frame whose payload is at hand.
    ///
    /// # Errors
    ///
    /// As [`FrameMeta::for_len`].
    #[must_use = "handle a frame that cannot be described"]
    pub fn describe(
        header: &UAttributesRef<'_>,
        payload: Option<&[u8]>,
        format: WireFormatId,
    ) -> Result<Self, UStatusCode> {
        match payload {
            Some(bytes) => FrameMeta::for_len(header, Some(bytes.len()), format),
            None => FrameMeta::for_len(header, None, format),
        }
    }

    /// Record how much of the described payload was written. A transport calls
    /// this at commit, so that receivers see the length that was published.
    ///
    /// # Errors
    ///
    /// [`UCode::InvalidArgument`] unless
    /// [`sizing.admits`](PayloadSizing::admits) the written length. The
    /// description is then unchanged.
    pub fn record_written(
        &mut self,
        sizing: PayloadSizing,
        written: Option<u32>,
    ) -> Result<(), UStatusCode> {
        if sizing.admits(self.payload_len, written) {
            self.payload_len = written;
            Ok(())
        } else {
            Err(UStatusCode::from_code(UCode::InvalidArgument))
        }
    }

    /// The header of the frame.
    #[must_use = "borrows the header without side effects"]
    pub const fn attributes(&self) -> &UAttributes<TOKEN_CAP, TRACE_CAP> {
        &self.attributes
    }

    /// The payload length in bytes, or `None` for an absent payload.
    #[must_use]
    pub const fn payload_len(&self) -> Option<u32> {
        self.payload_len
    }

    /// The format of the frame's bytes.
    #[must_use = "the wire format"]
    pub const fn wire_format(&self) -> WireFormatId {
        self.format
    }

    /// Whether `payload` has the described presence and length.
    #[must_use]
    pub fn describes(&self, payload: Option<&[u8]>) -> bool {
        len_describes(self.payload_len, payload)
    }
}

/// Equal headers, lengths and formats. Not constant-time, because the header
/// may hold a token.
impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> PartialEq for FrameMeta<TOKEN_CAP, TRACE_CAP> {
    fn eq(&self, other: &Self) -> bool {
        let same_len = match (self.payload_len, other.payload_len) {
            (None, None) => true,
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        same_len && self.format == other.format && self.attributes == other.attributes
    }
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> Eq for FrameMeta<TOKEN_CAP, TRACE_CAP> {}

/// Setup-configured access class governing how a receiver may read a live
/// loaned payload on an [`Rx`](crate::Rx) route.
///
/// Fixed at route preparation from [`AdmissionPath`] (`DirectTrustedSealed`
/// maps to [`Self::Held`]; `SnapshotUntrustedWriter` maps to
/// [`Self::SourceAccess`]) and never relaxed at run time.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum LoanAccessClass {
    /// Trusted, sealed writer: direct `&[u8]` borrow via
    /// [`Rx::payload`](crate::Rx::payload) is permitted.
    Held,
    /// Untrusted or concurrently-writable producer: direct `&[u8]` borrow via
    /// [`Rx::payload`](crate::Rx::payload) must be refused with
    /// [`UStatusCode::FAILED_PRECONDITION`](crate::UStatusCode::FAILED_PRECONDITION);
    /// callers copy out via [`Rx::copy_payload_into`](crate::Rx::copy_payload_into).
    SourceAccess,
}

/// Per-arrival evidence reported by [`Rx::lease_evidence`](crate::Rx::lease_evidence)
/// for a live [`RxLease`](crate::lease::RxLease).
///
/// Carries the source payload buffer base address (`0` when payload is absent
/// or unaddressed), validated payload alignment, loaned extent, initialized
/// payload byte length, backend pool or writer generation, and setup-configured
/// [`LoanAccessClass`] without exposing raw payload bytes.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct LeaseEvidence {
    /// Source payload buffer base address in bytes (`0` when payload is absent
    /// or unaddressed).
    pub payload_base: usize,
    /// Validated power-of-two payload address alignment in bytes.
    pub payload_align: u32,
    /// Total loaned payload extent in bytes (`>= initialized_len`).
    pub extent: u32,
    /// Number of initialized payload bytes (`0` when payload is absent or empty).
    pub initialized_len: u32,
    /// Backend pool, slot, or writer generation associated with this arrival.
    pub generation: u64,
    /// Setup-configured access class governing how payload bytes may be read.
    pub access_class: LoanAccessClass,
}

impl LeaseEvidence {
    /// Whether `payload_align` is a nonzero power of two,
    /// `initialized_len <= extent`, and any non-zero `payload_base` is aligned
    /// to `payload_align` without address overflow across `extent`.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        let align_ok = self.payload_align != 0
            && (self.payload_align & self.payload_align.wrapping_sub(1)) == 0;
        let len_ok = self.initialized_len <= self.extent;
        let base_ok = if self.payload_base == 0 {
            true
        } else {
            let align_mask = (self.payload_align as usize).wrapping_sub(1);
            (self.payload_base & align_mask) == 0
                && self
                    .payload_base
                    .checked_add(self.extent as usize)
                    .is_some()
        };
        align_ok && len_ok && base_ok
    }
}

/// How a reader may access a route's payloads. It is fixed when the route is
/// prepared and never falls back at run time.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum AdmissionPath {
    /// The writers are trusted and a loan is sealed against them, so the
    /// payload is read in place.
    DirectTrustedSealed,
    /// A writer may be untrusted or still writing, so the reader takes one
    /// coherent private snapshot before parsing.
    SnapshotUntrustedWriter,
}

impl AdmissionPath {
    /// Classify the receive [`LoanAccessClass`] implied by this admission path.
    pub const fn loan_access_class(self) -> LoanAccessClass {
        match self {
            AdmissionPath::DirectTrustedSealed => LoanAccessClass::Held,
            AdmissionPath::SnapshotUntrustedWriter => LoanAccessClass::SourceAccess,
        }
    }
}

/// Which operations a route allows.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum RouteDirection {
    /// Frames can only be sent.
    SendOnly,
    /// Frames can only be received.
    ReceiveOnly,
    /// Frames can be sent and received.
    Bidirectional,
}

impl RouteDirection {
    /// Whether frames can be sent.
    #[must_use]
    pub const fn allows_send(self) -> bool {
        match self {
            RouteDirection::SendOnly | RouteDirection::Bidirectional => true,
            RouteDirection::ReceiveOnly => false,
        }
    }

    /// Whether frames can be received.
    #[must_use]
    pub const fn allows_receive(self) -> bool {
        match self {
            RouteDirection::ReceiveOnly | RouteDirection::Bidirectional => true,
            RouteDirection::SendOnly => false,
        }
    }
}

/// How a written payload may differ from its reservation.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum PayloadSizing {
    /// A payload may be shorter than its reservation.
    Bounded,
    /// A payload has exactly the requested reservation length. The route maximum is only a ceiling.
    Fixed,
}

impl PayloadSizing {
    /// Whether `written` may be committed into a reservation for `reserved`.
    /// Presence never changes, and nothing is longer than its reservation.
    ///
    /// ```
    /// use up_core::frame::PayloadSizing::{Bounded, Fixed};
    ///
    /// assert!(Bounded.admits(Some(8), Some(5)) && !Fixed.admits(Some(8), Some(5)));
    /// assert!(!Bounded.admits(Some(8), Some(9)) && !Bounded.admits(Some(0), None));
    /// ```
    #[must_use]
    pub const fn admits(self, reserved: Option<u32>, written: Option<u32>) -> bool {
        match (reserved, written) {
            (None, None) => true,
            (Some(most), Some(len)) => match self {
                PayloadSizing::Bounded => len <= most,
                PayloadSizing::Fixed => len == most,
            },
            _ => false,
        }
    }
}

/// What a route needs. A transport admits or refuses it once, when the route is
/// prepared.
///
/// ```
/// use up_core::frame::{AdmissionPath, PayloadSizing};
/// use up_core::{RouteDirection, RouteSetup, UStatusCode};
///
/// let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::SendOnly, 64, 1500)?
///     .with_sizing(PayloadSizing::Fixed)
///     .with_max_metadata_len(256);
/// assert_eq!((setup.align(), setup.max_payload_len()), (64, 1500));
/// assert_eq!(setup.max_metadata_len(), Some(256));
/// # Ok::<(), UStatusCode>(())
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub struct RouteSetup {
    path: AdmissionPath,
    direction: RouteDirection,
    align: u32,
    max_payload_len: u32,
    max_metadata_len: Option<u32>,
    sizing: PayloadSizing,
}

impl RouteSetup {
    /// A route for payloads of up to `max_payload_len` bytes, aligned to
    /// `align`. Payloads are [`PayloadSizing::Bounded`] and the metadata has no
    /// limit beyond the transport's own.
    ///
    /// # Errors
    ///
    /// [`UCode::InvalidArgument`] unless `align` is a power of two from 1 to
    /// 4096.
    #[must_use = "handle an invalid alignment"]
    pub const fn new(
        path: AdmissionPath,
        direction: RouteDirection,
        align: u32,
        max_payload_len: u32,
    ) -> Result<RouteSetup, UStatusCode> {
        if is_route_align(align) {
            Ok(RouteSetup {
                path,
                direction,
                align,
                max_payload_len,
                max_metadata_len: None,
                sizing: PayloadSizing::Bounded,
            })
        } else {
            Err(UStatusCode::from_code(UCode::InvalidArgument))
        }
    }

    /// The same setup with encoded metadata limited to `len` bytes.
    #[must_use = "returns the changed setup"]
    pub const fn with_max_metadata_len(self, len: u32) -> RouteSetup {
        RouteSetup {
            path: self.path,
            direction: self.direction,
            align: self.align,
            max_payload_len: self.max_payload_len,
            max_metadata_len: Some(len),
            sizing: self.sizing,
        }
    }

    /// The same setup with another sizing rule.
    #[must_use = "returns the changed setup"]
    pub const fn with_sizing(self, sizing: PayloadSizing) -> RouteSetup {
        RouteSetup {
            path: self.path,
            direction: self.direction,
            align: self.align,
            max_payload_len: self.max_payload_len,
            max_metadata_len: self.max_metadata_len,
            sizing,
        }
    }

    /// How a reader may access the payloads.
    #[must_use = "the admission path"]
    pub const fn path(&self) -> AdmissionPath {
        self.path
    }

    /// Receive [`LoanAccessClass`] implied by this route's [`AdmissionPath`].
    #[must_use = "the receive loan access class"]
    pub const fn loan_access_class(&self) -> LoanAccessClass {
        self.path.loan_access_class()
    }

    /// Which operations the route allows.
    #[must_use = "the direction"]
    pub const fn direction(&self) -> RouteDirection {
        self.direction
    }

    /// The payload alignment in bytes: a power of two, at most 4096.
    #[must_use]
    pub const fn align(&self) -> u32 {
        self.align
    }

    /// The largest payload in bytes.
    #[must_use]
    pub const fn max_payload_len(&self) -> u32 {
        self.max_payload_len
    }

    /// The largest encoded metadata in bytes, or `None` for the transport's own
    /// limit.
    #[must_use]
    pub const fn max_metadata_len(&self) -> Option<u32> {
        self.max_metadata_len
    }

    /// How a written payload may differ from its reservation.
    #[must_use = "the sizing rule"]
    pub const fn sizing(&self) -> PayloadSizing {
        self.sizing
    }
}

/// Whether `align` is a power of two from 1 to 4096. A bit test, so that no
/// jump table is generated.
const fn is_route_align(align: u32) -> bool {
    if align == 0 || align > MAX_ROUTE_ALIGN {
        return false;
    }
    // `align >= 1`, so the subtraction never wraps.
    (align & align.wrapping_sub(1)) == 0
}

/// Names one transport instance. Route handles and slot tokens carry it, so a
/// transport can refuse what another instance issued.
///
/// The integrator chooses the numbers and must give each instance its own: two
/// instances with the same origin cannot tell their tokens apart.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialOrd, Ord))]
pub struct TransportOrigin(pub u32);

impl PartialEq for TransportOrigin {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for TransportOrigin {}

/// The name of a prepared route. A transport refuses a handle from another
/// origin, or with a generation that is not the route's current one.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialOrd, Ord))]
pub struct RouteHandle {
    origin: TransportOrigin,
    index: u32,
    generation: u32,
}

impl RouteHandle {
    /// Name a route. This is for transport implementations, which check every
    /// field again when the handle is used.
    #[must_use = "the constructed handle"]
    pub const fn new(origin: TransportOrigin, index: u32, generation: u32) -> RouteHandle {
        RouteHandle {
            origin,
            index,
            generation,
        }
    }

    /// The transport instance that prepared the route.
    #[must_use = "the issuing instance"]
    pub const fn origin(&self) -> TransportOrigin {
        self.origin
    }

    /// The route index.
    #[must_use]
    pub const fn index(&self) -> u32 {
        self.index
    }

    /// The generation the route was prepared with.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.generation
    }
}

impl PartialEq for RouteHandle {
    fn eq(&self, other: &Self) -> bool {
        self.origin == other.origin
            && self.index == other.index
            && self.generation == other.generation
    }
}

impl Eq for RouteHandle {}

/// A route handle statically typed for sending frames (`SendOnly` or split from `Bidirectional`).
///
/// Trying to pass an [`RxRoute`] where a `TxRoute` is required fails to compile:
///
/// ```compile_fail,E0308
/// use up_core::frame::{RxRoute, TxRoute};
///
/// fn take_tx(_: TxRoute) {}
/// fn reject_rx_on_tx(rx_route: RxRoute) {
///     take_tx(rx_route);
/// }
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialOrd, Ord))]
pub struct TxRoute(RouteHandle);

impl TxRoute {
    /// Wrap a route handle as a transmit route. Intended for transport
    /// implementations and validated directional route builders.
    #[must_use = "the transmit route handle"]
    pub const fn new(handle: RouteHandle) -> TxRoute {
        TxRoute(handle)
    }

    /// Wrap an admitted route handle after verifying that `setup` allows sending.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] when `setup` is receive-only.
    #[must_use = "handle a receive-only route setup"]
    pub const fn from_setup(
        handle: RouteHandle,
        setup: RouteSetup,
    ) -> Result<TxRoute, UStatusCode> {
        if setup.direction().allows_send() {
            Ok(TxRoute(handle))
        } else {
            Err(UStatusCode::from_code(UCode::FailedPrecondition))
        }
    }

    /// The underlying untyped [`RouteHandle`].
    #[must_use = "the underlying route handle"]
    pub const fn handle(self) -> RouteHandle {
        self.0
    }
}

impl PartialEq for TxRoute {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for TxRoute {}

/// A route handle statically typed for receiving frames (`ReceiveOnly` or split from `Bidirectional`).
///
/// Trying to pass a [`TxRoute`] where an `RxRoute` is required fails to compile:
///
/// ```compile_fail,E0308
/// use up_core::frame::{RxRoute, TxRoute};
///
/// fn take_rx(_: RxRoute) {}
/// fn reject_tx_on_rx(tx_route: TxRoute) {
///     take_rx(tx_route);
/// }
/// ```
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialOrd, Ord))]
pub struct RxRoute(RouteHandle);

impl RxRoute {
    /// Wrap a route handle as a receive route. Intended for transport
    /// implementations and validated directional route builders.
    #[must_use = "the receive route handle"]
    pub const fn new(handle: RouteHandle) -> RxRoute {
        RxRoute(handle)
    }

    /// Wrap an admitted route handle after verifying that `setup` allows receiving.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] when `setup` is send-only.
    #[must_use = "handle a send-only route setup"]
    pub const fn from_setup(
        handle: RouteHandle,
        setup: RouteSetup,
    ) -> Result<RxRoute, UStatusCode> {
        if setup.direction().allows_receive() {
            Ok(RxRoute(handle))
        } else {
            Err(UStatusCode::from_code(UCode::FailedPrecondition))
        }
    }

    /// The underlying untyped [`RouteHandle`].
    #[must_use = "the underlying route handle"]
    pub const fn handle(self) -> RouteHandle {
        self.0
    }
}

impl PartialEq for RxRoute {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for RxRoute {}

/// A route handle statically typed for both sending and receiving (`Bidirectional`).
///
/// Call [`Self::split`] to obtain separate [`TxRoute`] and [`RxRoute`] handles
/// for independent producer and consumer contexts.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialOrd, Ord))]
pub struct BidiRoute(RouteHandle);

impl BidiRoute {
    /// Wrap a route handle as a bidirectional route. Intended for transport
    /// implementations and validated directional route builders.
    #[must_use = "the bidirectional route handle"]
    pub const fn new(handle: RouteHandle) -> BidiRoute {
        BidiRoute(handle)
    }

    /// Wrap an admitted route handle after verifying that `setup` allows both
    /// sending and receiving.
    ///
    /// # Errors
    ///
    /// [`UCode::FailedPrecondition`] unless `setup` is [`RouteDirection::Bidirectional`].
    #[must_use = "handle a one-way route setup"]
    pub const fn from_setup(
        handle: RouteHandle,
        setup: RouteSetup,
    ) -> Result<BidiRoute, UStatusCode> {
        if setup.direction().allows_send() && setup.direction().allows_receive() {
            Ok(BidiRoute(handle))
        } else {
            Err(UStatusCode::from_code(UCode::FailedPrecondition))
        }
    }

    /// The underlying untyped [`RouteHandle`].
    #[must_use = "the underlying route handle"]
    pub const fn handle(self) -> RouteHandle {
        self.0
    }

    /// Project the transmit half of this bidirectional route.
    #[must_use = "the transmit route half"]
    pub const fn tx(self) -> TxRoute {
        TxRoute(self.0)
    }

    /// Project the receive half of this bidirectional route.
    #[must_use = "the receive route half"]
    pub const fn rx(self) -> RxRoute {
        RxRoute(self.0)
    }

    /// Split into independent [`TxRoute`] and [`RxRoute`] capabilities.
    #[must_use = "the directional transmit and receive route halves"]
    pub const fn split(self) -> (TxRoute, RxRoute) {
        (TxRoute(self.0), RxRoute(self.0))
    }
}

impl PartialEq for BidiRoute {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for BidiRoute {}

/// Finite-drain guarantee advertised by an [`Rx`](crate::Rx) route for a fixed
/// [`DrainMark`].
///
/// Every [`Rx`](crate::Rx) backend guarantees that draining with one fixed
/// [`DrainMark`] terminates after a finite number of frames. Backends with a
/// single total commit sequence advertise [`Self::CommitOrdered`];
/// shared-memory receivers without a cross-process commit watermark advertise
/// [`Self::BoundedCount`] with an explicit finite frame ceiling.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
pub enum DrainProfile {
    /// Deliver only frames committed strictly before the captured [`DrainMark`].
    CommitOrdered,
    /// Deliver at most `max_frames` frames under one fixed [`DrainMark`],
    /// which may include concurrent arrivals up to that finite bound.
    BoundedCount {
        /// Maximum number of frames delivered under one fixed [`DrainMark`].
        max_frames: u32,
    },
}

/// Token bounding a finite receive drain loop, captured via
/// [`Rx::drain_mark`](crate::Rx::drain_mark).
///
/// Every transport guarantees that a drain loop using one fixed `DrainMark`
/// terminates after a finite number of frames, according to the route's
/// [`DrainProfile`]:
///
/// * Under [`DrainProfile::CommitOrdered`] (for example
///   [`Loopback`](crate::loopback::Loopback) or a local DMA ring), the mark
///   excludes every frame committed after it was captured.
/// * Under [`DrainProfile::BoundedCount`] (for example shared-memory
///   subscribers such as `iceoryx2`), the mark bounds the drain to at most
///   `max_frames` polls and may include concurrent arrivals up to that bound.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash, PartialOrd, Ord))]
pub struct DrainMark(pub u64);

/// `Hash`, redacted `Debug`, and cross-profile equality for frame metadata types.
#[cfg(not(charon))]
mod cold {
    use super::{
        BidiRoute, FrameMeta, FrameMetaRef, RouteHandle, RxHeader, RxRoute, TransportOrigin,
        TxRoute, WireFormatId,
    };
    use core::fmt;
    use core::hash::{Hash, Hasher};

    /// Prints logical received header fields without any secret credential material.
    impl fmt::Debug for RxHeader {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("RxHeader")
                .field("kind", &self.kind())
                .field("id", &self.id())
                .field("priority", &self.priority())
                .field("ttl", &self.ttl())
                .field("permission_level", &self.permission_level())
                .field("request_id", &self.request_id())
                .field("commstatus", &self.commstatus())
                .field("encoding", &self.encoding())
                .field("payload_len", &self.payload_len())
                .field("format", &self.wire_format())
                .finish()
        }
    }

    /// Prints every field except the token, delegating redaction to [`crate::UAttributesRef`].
    impl fmt::Debug for FrameMetaRef<'_> {
        #[inline]
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("FrameMetaRef")
                .field("attributes", &self.attributes)
                .field("payload_len", &self.payload_len)
                .field("format", &self.format)
                .finish()
        }
    }

    impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> PartialEq<FrameMetaRef<'_>>
        for FrameMeta<TOKEN_CAP, TRACE_CAP>
    {
        #[inline]
        fn eq(&self, other: &FrameMetaRef<'_>) -> bool {
            self.as_frame_ref() == *other
        }
    }

    impl Hash for WireFormatId {
        #[inline]
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }

    impl Hash for TransportOrigin {
        #[inline]
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }

    impl Hash for RouteHandle {
        #[inline]
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.origin.hash(state);
            self.index.hash(state);
            self.generation.hash(state);
        }
    }

    impl Hash for TxRoute {
        #[inline]
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }

    impl Hash for RxRoute {
        #[inline]
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }

    impl Hash for BidiRoute {
        #[inline]
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }
}
