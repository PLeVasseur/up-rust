// SPDX-License-Identifier: Apache-2.0
//! Owned headers.

use super::header::{
    same_encoding, same_kind, same_status, same_text, same_u32, same_uuid, same_uuri,
};
use super::text::{TokenSlot, MAX_TEXT_LEN};
use super::{
    EncodingId, TraceParent, TraceRules, UAttributesError, UAttributesRef,
    UAttributesValidationError, UMessageType, UPriority,
};
use crate::diag::{FaultCode, DOMAIN_ATTRIBUTES};
use crate::status::{RefusalCode, UStatusCode};
use crate::time::{evaluate_expiry, DurationMs, EpochMs, ExpiryStatus, TtlMs};
use crate::uri::{AuthorityName, EntityId, UUri};
use crate::uuid::UUID;

/// Which bounded header text field exceeded its destination profile capacity.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, PartialEq, Eq, Hash))]
#[repr(u8)]
pub enum HeaderTextField {
    /// Request credential token buffer (`TOKEN_CAP`).
    Token,
    /// W3C traceparent buffer (`TRACE_CAP`).
    TraceParent,
}

/// Refusal when a header's token or traceparent exceeds a profile's static budget.
///
/// `Copy` (`8` B); stores only which field overflowed and the destination capacity.
/// Neither `Debug` nor `Display` ever records or prints a token's bytes or length.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(PartialEq, Eq, Hash))]
pub struct BudgetExceeded {
    /// Which header text field exceeded the destination budget.
    pub field: HeaderTextField,
    /// Destination profile capacity in bytes (capped at `u32::MAX`).
    pub capacity: u32,
}

impl BudgetExceeded {
    /// Canonical [`RefusalCode`] corresponding to this profile-capacity refusal.
    pub const fn refusal_code(self) -> RefusalCode {
        RefusalCode::RESOURCE_EXHAUSTED
    }

    /// Map this budget refusal to [`UStatusCode::RESOURCE_EXHAUSTED`].
    pub const fn to_status_code(self) -> UStatusCode {
        self.refusal_code().to_status_code()
    }

    /// Map this budget refusal to the matching [`UAttributesError`] variant.
    pub const fn to_attributes_error(self) -> UAttributesError {
        match self.field {
            HeaderTextField::Token => UAttributesError::TokenTooLong,
            HeaderTextField::TraceParent => UAttributesError::TraceParentTooLong,
        }
    }

    /// Packed 4-byte [`FaultCode`] under [`DOMAIN_ATTRIBUTES`] (`detail 6..=7`).
    ///
    /// Records the overflowing field kind only — never token bytes or token length.
    pub const fn fault_code(self) -> FaultCode {
        let detail = match self.field {
            HeaderTextField::Token => 6,
            HeaderTextField::TraceParent => 7,
        };
        FaultCode::for_domain_refusal(DOMAIN_ATTRIBUTES, detail, self.refusal_code())
    }
}

const fn cap_u32(cap: usize) -> u32 {
    if cap > MAX_TEXT_LEN {
        0xFFFF_FFFF
    } else {
        cap as u32
    }
}

/// An owned header. The token is stored in an inline slot matching
/// [`TokenBuf<TOKEN_CAP>`](super::TokenBuf) and the traceparent in a
/// [`TraceParent<TRACE_CAP>`](TraceParent). Both capacities are explicit (or
/// selected via [`crate::profiles`]).
///
/// # Stack Budget
///
/// Inline size scales with `TOKEN_CAP + TRACE_CAP` plus fixed scalar and
/// [`UUri`] storage (bounded by [`crate::profiles::max_attributes_bytes`]):
/// - `profiles::compact::Attributes` (`0, 0`): `<= 368 B`
/// - `profiles::ecu::Attributes` (`512, 128`): `<= 1,008 B`
/// - `profiles::standard::Attributes` (`2048, 128`): `<= 2,544 B`
/// - `profiles::large_token::Attributes` (`4096, 128`): `<= 4,592 B`
///
/// On constrained stacks (`<= 4 KiB`), initialize once with [`Self::EMPTY`]
/// and populate in place with [`Self::init_validated`] or
/// [`Self::copy_from_raw_ref`] rather than returning [`Self::from_ref`] by
/// value across nested calls.
///
/// ```
/// use up_core::attributes::UAttributesError;
/// use up_core::profiles::{EcuAttributes, StandardAttributes};
/// use up_core::UAttributesRef;
///
/// let jwt = [b'j'; 1500];
/// let view = UAttributesRef::empty().with_token(&jwt[..512]);
/// let owned = EcuAttributes::from_ref(&view)?;
/// assert_eq!(owned.as_attributes_ref(), view);
///
/// let larger = UAttributesRef::empty().with_token(&jwt[..513]);
/// assert_eq!(EcuAttributes::from_ref(&larger).err(), Some(UAttributesError::TokenTooLong));
///
/// let full = UAttributesRef::empty().with_token(&jwt);
/// let mut standard = StandardAttributes::EMPTY;
/// standard.copy_from_raw_ref(&full)?;
/// assert_eq!(standard.as_attributes_ref(), full);
/// # Ok::<(), UAttributesError>(())
/// ```
///
/// [`Self::from_ref`] returns the owned header by value; for constrained
/// stacks (especially `Standard` and `LargeToken`), initialize destination
/// storage once with [`Self::EMPTY`] and populate it in place with
/// [`Self::init_validated`] or [`Self::copy_from_raw_ref`]. The header is
/// move-only and can be read through a borrow:
///
/// ```compile_fail,E0382
/// fn duplicate(header: up_core::profiles::EcuAttributes) -> [up_core::profiles::EcuAttributes; 2] {
///     [header, header]
/// }
/// ```
#[must_use]
pub struct UAttributes<const TOKEN_CAP: usize, const TRACE_CAP: usize> {
    kind: Option<UMessageType>,
    id: Option<UUID>,
    source: Option<UUri>,
    sink: Option<UUri>,
    priority: i32,
    ttl: u32,
    permission_level: Option<u32>,
    token: TokenSlot<TOKEN_CAP>,
    request_id: Option<UUID>,
    commstatus: Option<UStatusCode>,
    traceparent: Option<TraceParent<TRACE_CAP>>,
    encoding: Option<EncodingId>,
}

pub(crate) fn copy_uuri(address: Option<&UUri>) -> Option<UUri> {
    match address {
        Some(address) => Some(address.clone()),
        None => None,
    }
}

/// Overwrite an optional owned [`UUri`] in place without constructing a
/// 136-byte by-value copy on the caller's stack.
pub(crate) fn copy_uuri_into(dst: &mut Option<UUri>, address: Option<&UUri>) {
    match address {
        None => {
            *dst = None;
        }
        Some(src) => {
            if dst.is_none() {
                *dst = Some(UUri::from_packed_fields(
                    AuthorityName::empty(),
                    EntityId::from_packed(0),
                    0,
                    0,
                ));
            }
            if let Some(target) = dst {
                target.copy_from(src);
            }
        }
    }
}

pub(crate) fn text_too_long(bytes: Option<&[u8]>, limit: usize) -> bool {
    match bytes {
        Some(text) => text.len() > limit || text.len() > MAX_TEXT_LEN,
        None => false,
    }
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> UAttributes<TOKEN_CAP, TRACE_CAP> {
    /// Target-independent upper bound on [`Self`] storage size in bytes.
    pub const MAX_ATTRIBUTES_BYTES: usize =
        crate::profiles::max_attributes_bytes(TOKEN_CAP, TRACE_CAP);

    /// Whether [`Self`] fits within the `512` B by-value stack safety threshold.
    pub const STACK_SAFE_BY_VALUE: bool =
        Self::MAX_ATTRIBUTES_BYTES <= crate::profiles::STACK_VALUE_LIMIT;

    /// All-zero empty raw header matching [`Self::empty_raw`], suitable for `.bss` static placement.
    pub const EMPTY: Self = Self::empty_raw();

    /// An empty raw header matching [`UAttributesRef::empty`].
    ///
    /// Use this (or [`Self::EMPTY`]) to initialize destination storage before
    /// calling [`Self::init_validated`], [`Self::copy_from_raw_ref`], or
    /// [`USerializedWireCore::decode_into`](crate::wire::USerializedWireCore::decode_into).
    #[must_use = "an empty header destination"]
    pub const fn empty_raw() -> Self {
        Self {
            kind: None,
            id: None,
            source: None,
            sink: None,
            priority: 0,
            ttl: 0,
            permission_level: None,
            token: TokenSlot::EMPTY,
            request_id: None,
            commstatus: None,
            traceparent: None,
            encoding: None,
        }
    }

    /// Preflight whether `view`'s token and traceparent fit this profile's
    /// capacities without mutating any storage.
    pub(crate) fn fits_ref(view: &UAttributesRef<'_>) -> Result<(), UAttributesError> {
        if text_too_long(view.token, TOKEN_CAP) {
            return Err(UAttributesError::TokenTooLong);
        }
        if text_too_long(view.traceparent, TRACE_CAP) {
            return Err(UAttributesError::TraceParentTooLong);
        }
        Ok(())
    }

    fn copy_fields_from_ref(&mut self, view: &UAttributesRef<'_>) {
        self.token.put_into(view.token);
        TraceParent::put_into(&mut self.traceparent, view.traceparent);
        self.kind = view.kind;
        self.id = view.id;
        copy_uuri_into(&mut self.source, view.source);
        copy_uuri_into(&mut self.sink, view.sink);
        self.priority = view.priority;
        self.ttl = view.ttl;
        self.permission_level = view.permission_level;
        self.request_id = view.request_id;
        self.commstatus = view.commstatus;
        self.encoding = view.encoding;
    }

    /// Zero stored credential and traceparent bytes in place and reset every field to empty.
    ///
    /// Because `up-core` is `#![no_std]` and omits `Drop`, callers must invoke `clear` before
    /// discarding an owned header. Moving an owned header by value may leave unzeroed bitwise
    /// move residue on the caller's stack frame; for strict stack hygiene, initialize storage in
    /// place and clear it in place before the owner leaves scope.
    #[inline(never)]
    pub fn clear(&mut self) {
        self.token.put_into(None);
        TraceParent::put_into(&mut self.traceparent, None);
        self.kind = None;
        self.id = None;
        self.source = None;
        self.sink = None;
        self.priority = 0;
        self.ttl = 0;
        self.permission_level = None;
        self.request_id = None;
        self.commstatus = None;
        self.encoding = None;
    }

    /// Validate `view` under `rules` and `has_payload`, check both text
    /// capacities, and only then overwrite `self` in place.
    ///
    /// On any refusal `self` is left completely untouched and zero rejected
    /// credential bytes are copied into destination storage.
    ///
    /// # Errors
    ///
    /// [`UCode::InvalidArgument`](crate::status::UCode::InvalidArgument) if
    /// [`UAttributesRef::validate_with`] rejects `view`, otherwise
    /// [`UCode::ResourceExhausted`](crate::status::UCode::ResourceExhausted)
    /// if the token or traceparent exceeds this profile's capacity.
    #[must_use = "handle an invalid or over-capacity header"]
    pub fn init_validated(
        &mut self,
        view: &UAttributesRef<'_>,
        rules: TraceRules,
        has_payload: bool,
    ) -> Result<(), UStatusCode> {
        match view.validate_with(rules, has_payload) {
            Ok(()) => {}
            Err(error) => return Err(error.to_status_code()),
        }
        match self.copy_from_raw_ref(view) {
            Ok(()) => Ok(()),
            Err(error) => Err(error.to_status_code()),
        }
    }

    /// Overwrite this header in place from a borrowed view after checking both
    /// capacities. Any unused buffer tail or cleared credential is zeroed.
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TokenTooLong`] if the token exceeds `TOKEN_CAP`
    /// bytes, otherwise [`UAttributesError::TraceParentTooLong`] if the
    /// traceparent exceeds `TRACE_CAP`. On refusal `self` is unchanged.
    #[must_use = "handle text that does not fit"]
    pub fn copy_from_raw_ref(&mut self, view: &UAttributesRef<'_>) -> Result<(), UAttributesError> {
        match Self::fits_ref(view) {
            Ok(()) => {}
            Err(error) => return Err(error),
        }
        self.copy_fields_from_ref(view);
        Ok(())
    }

    /// Overwrite this header in place from a borrowed view after checking both
    /// capacities, returning a credential-length-redacted [`BudgetExceeded`] on overflow.
    ///
    /// # Errors
    ///
    /// [`BudgetExceeded`] naming [`HeaderTextField::Token`] (checked first) or
    /// [`HeaderTextField::TraceParent`] with the destination profile capacity.
    /// On refusal `self` is unchanged.
    #[must_use = "handle a header whose text exceeds destination profile capacity"]
    pub fn copy_from_ref_budget(
        &mut self,
        view: &UAttributesRef<'_>,
    ) -> Result<(), BudgetExceeded> {
        match self.copy_from_raw_ref(view) {
            Ok(()) => Ok(()),
            Err(UAttributesError::TokenTooLong) => Err(BudgetExceeded {
                field: HeaderTextField::Token,
                capacity: cap_u32(TOKEN_CAP),
            }),
            Err(_) => Err(BudgetExceeded {
                field: HeaderTextField::TraceParent,
                capacity: cap_u32(TRACE_CAP),
            }),
        }
    }

    /// Copy any source capacity profile's header into `self` in place (`O(1)` stack).
    ///
    /// Works for both widening and narrowing copies. Preflights both capacities
    /// before mutating `self`.
    ///
    /// # Errors
    ///
    /// [`BudgetExceeded`] if `src`'s active token or traceparent exceeds this
    /// profile's capacity. On refusal `self` is unchanged.
    #[must_use = "handle a header whose text exceeds destination profile capacity"]
    pub fn copy_from_profile<const SRC_T: usize, const SRC_R: usize>(
        &mut self,
        src: &UAttributes<SRC_T, SRC_R>,
    ) -> Result<(), BudgetExceeded> {
        self.copy_from_ref_budget(&src.as_attributes_ref())
    }

    /// Infallibly widen a compile-time-proven narrower profile's header into `self` in place.
    ///
    /// Compiles only when [`crate::profiles::Custom<SRC_T, SRC_R>`] implements
    /// [`crate::profiles::WidensTo`] for [`crate::profiles::Custom<TOKEN_CAP, TRACE_CAP>`].
    pub fn widen_from<const SRC_T: usize, const SRC_R: usize>(
        &mut self,
        src: &UAttributes<SRC_T, SRC_R>,
    ) where
        crate::profiles::Custom<SRC_T, SRC_R>:
            crate::profiles::WidensTo<crate::profiles::Custom<TOKEN_CAP, TRACE_CAP>>,
    {
        let _ = self.copy_from_profile(src);
    }

    /// Copy a borrowed header after preflighting both text capacities.
    ///
    /// # Stack usage
    ///
    /// Returns `Result<Self, _>` by value, which materializes `2x–3x` the
    /// header size on stack (`> 4 KiB` for `Standard` and `LargeToken`). On
    /// constrained bare-metal stacks, initialize storage once with
    /// [`Self::EMPTY`] and populate it in place via [`Self::init_validated`] or
    /// [`Self::copy_from_raw_ref`].
    ///
    /// # Errors
    ///
    /// [`UAttributesError::TokenTooLong`] if the token exceeds `TOKEN_CAP`
    /// bytes, otherwise [`UAttributesError::TraceParentTooLong`] if the
    /// traceparent exceeds `TRACE_CAP`. Nothing is shortened and no credential
    /// bytes are copied on refusal.
    #[must_use = "handle text that does not fit"]
    pub fn from_ref(view: &UAttributesRef<'_>) -> Result<Self, UAttributesError> {
        if text_too_long(view.token, TOKEN_CAP) {
            return Err(UAttributesError::TokenTooLong);
        }
        if text_too_long(view.traceparent, TRACE_CAP) {
            return Err(UAttributesError::TraceParentTooLong);
        }
        let (credentials, trace) = (view.token, view.traceparent);
        let token = match credentials {
            None => TokenSlot::EMPTY,
            Some(bytes) => match TokenSlot::from_bytes(bytes) {
                Ok(text) => text,
                Err(error) => return Err(error),
            },
        };
        let traceparent = match trace {
            None => None,
            Some(bytes) => match TraceParent::from_bytes(bytes) {
                Ok(text) => Some(text),
                Err(error) => return Err(error),
            },
        };
        Ok(UAttributes {
            kind: view.kind,
            id: view.id,
            source: copy_uuri(view.source),
            sink: copy_uuri(view.sink),
            priority: view.priority,
            ttl: view.ttl,
            permission_level: view.permission_level,
            token,
            request_id: view.request_id,
            commstatus: view.commstatus,
            traceparent,
            encoding: view.encoding,
        })
    }

    /// Same-capacity field-wise snapshot directly into destination storage
    /// without materializing a borrowed [`UAttributesRef`] stack temporary.
    #[inline(never)]
    pub(crate) fn snapshot_into(&self, dst: &mut Self) {
        dst.token.put_into(self.token.as_bytes());
        TraceParent::put_into(&mut dst.traceparent, self.traceparent());
        dst.kind = self.kind;
        dst.id = self.id;
        copy_uuri_into(&mut dst.source, self.source());
        copy_uuri_into(&mut dst.sink, self.sink());
        dst.priority = self.priority;
        dst.ttl = self.ttl;
        dst.permission_level = self.permission_level;
        dst.request_id = self.request_id;
        dst.commstatus = self.commstatus;
        dst.encoding = self.encoding;
    }

    /// Borrow as the header that was copied.
    #[must_use = "borrows the header without side effects"]
    pub fn as_attributes_ref(&self) -> UAttributesRef<'_> {
        UAttributesRef {
            kind: self.kind,
            id: self.id,
            source: self.source(),
            sink: self.sink(),
            priority: self.priority,
            ttl: self.ttl,
            permission_level: self.permission_level,
            token: self.token(),
            request_id: self.request_id,
            commstatus: self.commstatus,
            traceparent: self.traceparent(),
            encoding: self.encoding,
        }
    }

    /// The message type. `None` is the unset type.
    #[must_use]
    pub const fn kind(&self) -> Option<UMessageType> {
        self.kind
    }

    /// The message identifier.
    #[must_use]
    pub const fn id(&self) -> Option<UUID> {
        self.id
    }

    /// The sending endpoint.
    #[must_use]
    pub const fn source(&self) -> Option<&UUri> {
        match &self.source {
            Some(address) => Some(address),
            None => None,
        }
    }

    /// The destination or authority restriction.
    #[must_use]
    pub const fn sink(&self) -> Option<&UUri> {
        match &self.sink {
            Some(address) => Some(address),
            None => None,
        }
    }

    /// The open priority number.
    #[must_use]
    pub const fn priority(&self) -> i32 {
        self.priority
    }

    /// The time to live in milliseconds. Zero is absent.
    #[must_use]
    pub const fn ttl(&self) -> u32 {
        self.ttl
    }

    /// The positive time to live, or `None` when `self.ttl() == 0`.
    #[must_use]
    pub const fn ttl_ms(&self) -> Option<TtlMs> {
        TtlMs::new(self.ttl)
    }

    /// Fail-closed 3-state TTL evaluation at `now`.
    ///
    /// Returns [`ExpiryStatus::Unbounded`] when `ttl == 0`, and fails closed
    /// with [`ExpiryStatus::Expired`] whenever `ttl > 0` and `id` is missing
    /// (`None`) or not a valid uProtocol UUIDv7.
    pub const fn expiry_status_at(&self, now: EpochMs) -> ExpiryStatus {
        evaluate_expiry(self.id, self.ttl, now)
    }

    /// Fail-closed expiry predicate at `now`.
    ///
    /// Returns `true` when `ttl > 0` and `id` is missing, non-UUIDv7, or
    /// `created + ttl < now`.
    #[must_use]
    pub const fn is_expired_at(&self, now: EpochMs) -> bool {
        self.expiry_status_at(now).is_expired()
    }

    /// Remaining duration until the inclusive deadline at `now`, or `None` if
    /// unbounded or expired (including missing/non-v7 ID with `ttl > 0`).
    #[must_use]
    pub const fn remaining_ttl_at(&self, now: EpochMs) -> Option<DurationMs> {
        self.expiry_status_at(now).remaining()
    }

    /// Decode [`Self::priority`] into a canonical [`UPriority`] (`Ok(None)`
    /// for unset `0`).
    ///
    /// # Errors
    ///
    /// [`UAttributesError::UnknownPriority`] for a priority outside `0..=7`.
    #[must_use = "handle an unknown priority"]
    pub const fn priority_class(&self) -> Result<Option<UPriority>, UAttributesError> {
        UPriority::from_i32(self.priority)
    }

    /// The permission level.
    #[must_use]
    pub const fn permission_level(&self) -> Option<u32> {
        self.permission_level
    }

    /// Explicitly expose the stored request credentials, if present, for
    /// auditable auth and wire boundaries and never for logging.
    #[must_use]
    pub fn expose_token(&self) -> Option<&[u8]> {
        self.token.as_bytes()
    }

    /// Constant-time comparison of the stored token against `expected`.
    /// Returns `false` when no token is present.
    #[must_use]
    pub fn token_ct_eq(&self, expected: &[u8]) -> bool {
        self.token.ct_eq_bytes(expected)
    }

    /// The request credentials, for explicit use and never for logging.
    ///
    /// Prefer [`Self::expose_token`] at credential boundaries so secret reads
    /// stay grep-auditable.
    #[must_use]
    pub fn token(&self) -> Option<&[u8]> {
        self.expose_token()
    }

    /// The correlation identifier.
    #[must_use]
    pub const fn request_id(&self) -> Option<UUID> {
        self.request_id
    }

    /// The communication status.
    #[must_use]
    pub const fn commstatus(&self) -> Option<UStatusCode> {
        self.commstatus
    }

    /// The distributed tracing context.
    #[must_use]
    pub fn traceparent(&self) -> Option<&[u8]> {
        match &self.traceparent {
            Some(text) => Some(text.as_bytes()),
            None => None,
        }
    }

    /// The payload encoding.
    #[must_use]
    pub const fn encoding(&self) -> Option<EncodingId> {
        self.encoding
    }

    /// [`UAttributesRef::is_valid_with`] on this header.
    #[must_use]
    pub fn is_valid_with(&self, rules: TraceRules, has_payload: bool) -> bool {
        self.as_attributes_ref().is_valid_with(rules, has_payload)
    }

    /// [`UAttributesRef::is_valid`] on this header.
    #[must_use]
    pub fn is_valid(&self, has_payload: bool) -> bool {
        self.as_attributes_ref().is_valid(has_payload)
    }

    /// [`UAttributesRef::validate_with`] on this header.
    ///
    /// # Errors
    ///
    /// The first rule that the header breaks.
    pub fn validate_with(
        &self,
        rules: TraceRules,
        has_payload: bool,
    ) -> Result<(), UAttributesValidationError> {
        self.as_attributes_ref().validate_with(rules, has_payload)
    }

    /// [`UAttributesRef::validate`] on this header.
    ///
    /// # Errors
    ///
    /// The first rule that the header breaks.
    pub fn validate(&self, has_payload: bool) -> Result<(), UAttributesValidationError> {
        self.as_attributes_ref().validate(has_payload)
    }
}

/// Field-wise equality; stored text compares its active bytes. Not
/// constant-time, so do not use it to check a credential.
impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> PartialEq
    for UAttributes<TOKEN_CAP, TRACE_CAP>
{
    fn eq(&self, other: &Self) -> bool {
        same_kind(self.kind, other.kind)
            && same_uuid(self.id, other.id)
            && same_uuri(self.source(), other.source())
            && same_uuri(self.sink(), other.sink())
            && self.priority == other.priority
            && self.ttl == other.ttl
            && same_u32(self.permission_level, other.permission_level)
            && same_text(self.token(), other.token())
            && same_uuid(self.request_id, other.request_id)
            && same_status(self.commstatus, other.commstatus)
            && same_text(self.traceparent(), other.traceparent())
            && same_encoding(self.encoding, other.encoding)
    }
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> Eq for UAttributes<TOKEN_CAP, TRACE_CAP> {}
