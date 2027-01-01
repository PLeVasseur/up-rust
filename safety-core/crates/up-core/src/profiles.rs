// SPDX-License-Identifier: Apache-2.0
//! Explicit `#![no_std]` capacity profiles, scoped profile modules, ZST markers,
//! size upper bounds, and compile-time widening proofs.
//!
//! # Verification
//! - **Formal spec (`v0.12.0`):** `UPProtocol.Spec.Basics.Envelope`,
//!   `UPProtocol.Spec.Basics.Startup`
//! - **Proof bridge:** `UpCoreProfiles`, `UpCorePlatform.Capacity`,
//!   `UpCoreAttributes.Owned`
//! - **Bare-metal ELF probes:** `elf:audit_ecu_rpc_and_profiles`
//! - **Safety bounds:** `#![no_std]`, `#![forbid(unsafe_code)]`, zero implicit
//!   default capacities, compile-time `WidensTo` monotonicity proofs.
//!
//! # Stack Budget
//!
//! `up-core` has no implicit default const capacities: every owned buffer
//! declares its token and traceparent bounds explicitly, either through a scoped
//! profile module (`use up_core::prelude::*; use up_core::profiles::ecu::*;`),
//! flat prefixed aliases ([`CompactAttributes`]..[`LargeTokenAttributes`]), or
//! explicit const generic arguments. Only profiles with `STACK_SAFE_BY_VALUE == true`
//! ([`compact`], [`traced`]) should be returned by value across nested bare-metal calls;
//! initialize larger profiles in `.bss` via `EMPTY` and populate in place.
//!
//! | Profile family | Module | `(TOKEN_CAP, TRACE_CAP)` | `MAX_FRAME_META_BYTES` | By-value stack safe |
//! |---|---|---|---|---|
//! | [`Compact`] | [`compact`] | `(0, 0)` | `384` B | Yes |
//! | [`Traced`] | [`traced`] | `(0, 55)` | `440` B | Yes |
//! | [`Narrow`] | [`narrow`] | `(256, 128)` | `768` B | No |
//! | [`Ecu`] | [`ecu`] | `(512, 128)` | `1,024` B | No |
//! | [`Standard`] | [`standard`] | `(2048, 128)` | `2,560` B | No |
//! | [`LargeTokenProfile`] | [`large_token`] | `(4096, 128)` | `4,608` B | No |

use crate::attributes::{BudgetExceeded, TokenBuf, TraceParent, UAttributes, UAttributesRef};
use crate::frame::{FrameMeta, FrameMetaRef};
use crate::platform::CapacityProfile;

/// Maximum `FrameMeta` / `UAttributes` byte upper bound considered safe to construct by value
/// on constrained bare-metal stacks (`512` B).
pub const STACK_VALUE_LIMIT: usize = 512;

/// Round `n` up to the next 4-byte boundary without overflow.
const fn align4(n: usize) -> usize {
    let rounded = n.saturating_add(3);
    rounded.wrapping_sub(rounded & 3)
}

/// Target-independent upper bound on [`UAttributes<TOKEN_CAP, TRACE_CAP>`] size in bytes.
#[must_use]
pub const fn max_attributes_bytes(token_cap: usize, trace_cap: usize) -> usize {
    368usize
        .saturating_add(align4(token_cap))
        .saturating_add(align4(trace_cap))
}

/// Target-independent upper bound on [`FrameMeta<TOKEN_CAP, TRACE_CAP>`] size in bytes.
#[must_use]
pub const fn max_frame_meta_bytes(token_cap: usize, trace_cap: usize) -> usize {
    max_attributes_bytes(token_cap, trace_cap).saturating_add(16)
}

/// Zero-sized capacity-profile marker binding `(TOKEN_CAP, TRACE_CAP)` at the type level.
///
/// The six standard profiles ([`Compact`], [`Traced`], [`Narrow`], [`Ecu`],
/// [`Standard`], [`LargeTokenProfile`]) are type aliases of `Custom<T, R>`.
#[must_use]
#[derive(Copy, Clone)]
#[cfg_attr(not(charon), derive(Debug, Default, PartialEq, Eq, Hash))]
pub struct Custom<const TOKEN_CAP: usize, const TRACE_CAP: usize>;

/// Zero-sized marker trait describing a `#![no_std]` header capacity profile.
///
/// Every method borrows or mutates existing storage in place (never returning
/// an abstract associated type by value) so generic callers incur zero stack
/// copies and zero generic destructor paths.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a `HeaderProfile` capacity marker",
    note = "use a profile marker from `up_core::profiles` (`Compact`, `Traced`, `Narrow`, `Ecu`, `Standard`, `LargeTokenProfile`, or `Custom<TOKEN_CAP, TRACE_CAP>`)"
)]
pub trait HeaderProfile: Copy {
    /// Inline credential token buffer capacity in bytes.
    const TOKEN_CAP: usize;
    /// Inline W3C traceparent buffer capacity in bytes.
    const TRACE_CAP: usize;
    /// Target-independent upper bound on [`Self::Attributes`] size in bytes.
    const MAX_ATTRIBUTES_BYTES: usize;
    /// Target-independent upper bound on [`Self::FrameMeta`] size in bytes.
    const MAX_FRAME_META_BYTES: usize;
    /// Whether [`Self::FrameMeta`] fits within [`STACK_VALUE_LIMIT`] (`<= 512` B).
    const STACK_SAFE_BY_VALUE: bool;

    /// Owned message attributes type for this profile.
    type Attributes;
    /// Owned frame metadata type for this profile.
    type FrameMeta;
    /// Inline credential token buffer for this profile.
    type TokenBuf;
    /// Inline W3C traceparent buffer for this profile.
    type TraceParent;

    /// Borrow owned attributes as a capacity-erased [`UAttributesRef`].
    fn as_attributes_ref(attrs: &Self::Attributes) -> UAttributesRef<'_>;

    /// Borrow owned frame metadata as a capacity-erased [`FrameMetaRef`].
    fn as_frame_ref(metadata: &Self::FrameMeta) -> FrameMetaRef<'_>;

    /// Overwrite owned attributes in place from a borrowed view after preflighting capacities.
    ///
    /// # Errors
    ///
    /// [`BudgetExceeded`] if token or traceparent exceeds this profile's capacity; `dst` is unchanged.
    #[must_use = "handle a header whose text exceeds profile capacity"]
    fn copy_attributes_from_ref(
        dst: &mut Self::Attributes,
        view: &UAttributesRef<'_>,
    ) -> Result<(), BudgetExceeded>;

    /// Overwrite owned frame metadata in place from a borrowed reference after preflighting capacities.
    ///
    /// # Errors
    ///
    /// [`BudgetExceeded`] if token or traceparent exceeds this profile's capacity; `dst` is unchanged.
    #[must_use = "handle metadata exceeding profile capacity"]
    fn copy_frame_from_ref(
        dst: &mut Self::FrameMeta,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<(), BudgetExceeded>;

    /// Clear owned attributes in place, zeroing stored credentials.
    fn clear_attributes(attrs: &mut Self::Attributes);

    /// Clear owned frame metadata in place, zeroing stored credentials.
    fn clear_frame(metadata: &mut Self::FrameMeta);
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> HeaderProfile
    for Custom<TOKEN_CAP, TRACE_CAP>
{
    const TOKEN_CAP: usize = TOKEN_CAP;
    const TRACE_CAP: usize = TRACE_CAP;
    const MAX_ATTRIBUTES_BYTES: usize = max_attributes_bytes(TOKEN_CAP, TRACE_CAP);
    const MAX_FRAME_META_BYTES: usize = max_frame_meta_bytes(TOKEN_CAP, TRACE_CAP);
    const STACK_SAFE_BY_VALUE: bool = Self::MAX_FRAME_META_BYTES <= STACK_VALUE_LIMIT;

    type Attributes = UAttributes<TOKEN_CAP, TRACE_CAP>;
    type FrameMeta = FrameMeta<TOKEN_CAP, TRACE_CAP>;
    type TokenBuf = TokenBuf<TOKEN_CAP>;
    type TraceParent = TraceParent<TRACE_CAP>;

    fn as_attributes_ref(attrs: &Self::Attributes) -> UAttributesRef<'_> {
        attrs.as_attributes_ref()
    }

    fn as_frame_ref(metadata: &Self::FrameMeta) -> FrameMetaRef<'_> {
        metadata.as_frame_ref()
    }

    fn copy_attributes_from_ref(
        dst: &mut Self::Attributes,
        view: &UAttributesRef<'_>,
    ) -> Result<(), BudgetExceeded> {
        dst.copy_from_ref_budget(view)
    }

    fn copy_frame_from_ref(
        dst: &mut Self::FrameMeta,
        metadata: &FrameMetaRef<'_>,
    ) -> Result<(), BudgetExceeded> {
        dst.copy_from_meta_ref(metadata)
    }

    fn clear_attributes(attrs: &mut Self::Attributes) {
        attrs.clear();
    }

    fn clear_frame(metadata: &mut Self::FrameMeta) {
        metadata.clear();
    }
}

/// Stable `const fn` bridge from a [`HeaderProfile`] marker to
/// [`CapacityProfile`], returning `None` if `TOKEN_CAP` or `TRACE_CAP` exceeds `u32::MAX`.
#[must_use]
pub const fn capacity_profile<P: HeaderProfile>(
    slots: u32,
    slot_bytes: u32,
    listeners: u32,
    waiters: u32,
    stack_bytes: u32,
) -> Option<CapacityProfile> {
    let token = match crate::platform::usize_to_u32(P::TOKEN_CAP) {
        Some(v) => v,
        None => return None,
    };
    let trace = match crate::platform::usize_to_u32(P::TRACE_CAP) {
        Some(v) => v,
        None => return None,
    };
    Some(CapacityProfile {
        token,
        trace,
        slots,
        slot_bytes,
        listeners,
        waiters,
        stack_bytes,
    })
}

/// Compact profile marker (`0` / `0` B).
pub type Compact = Custom<0, 0>;
/// Traced profile marker (`0` / `55` B).
pub type Traced = Custom<0, 55>;
/// Narrow profile marker (`256` / `128` B).
pub type Narrow = Custom<256, 128>;
/// ECU profile marker (`512` / `128` B).
pub type Ecu = Custom<512, 128>;
/// Standard profile marker (`2048` / `128` B).
pub type Standard = Custom<2048, 128>;
/// Large-token profile marker (`4096` / `128` B).
pub type LargeTokenProfile = Custom<4096, 128>;

/// Compile-time proof that `Self::TOKEN_CAP <= Dst::TOKEN_CAP` and
/// `Self::TRACE_CAP <= Dst::TRACE_CAP` across the 6 standard profiles:
/// `Compact(0, 0) <= Traced(0, 55) <= Narrow(256, 128) <= Ecu(512, 128) <= Standard(2048, 128) <= LargeTokenProfile(4096, 128)`.
///
/// Narrowing pairs intentionally do not implement this trait and fail to compile (`E0277`):
///
/// ```compile_fail,E0277
/// use up_core::profiles::{widen_frame_into, Ecu, EcuFrame, Standard, StandardFrame};
///
/// fn reject_narrowing(src: &StandardFrame, dst: &mut EcuFrame) {
///     widen_frame_into::<Standard, Ecu>(src, dst);
/// }
/// ```
///
/// ```compile_fail,E0277
/// use up_core::profiles::{EcuFrame, StandardFrame};
///
/// fn reject_narrowing_method(src: &StandardFrame, dst: &mut EcuFrame) {
///     dst.widen_from(src);
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "profile `{Self}` cannot infallibly widen into narrower profile `{Dst}`",
    note = "widen only from a smaller or equal profile (`Compact <= Traced <= Narrow <= Ecu <= Standard <= LargeTokenProfile`), or use fallible `copy_from_ref_budget` / `copy_from_meta_ref`"
)]
pub trait WidensTo<Dst> {}

macro_rules! impl_widens_to {
    ($src:ty => $($dst:ty),+ $(,)?) => {
        $(impl WidensTo<$dst> for $src {})+
    };
}

impl_widens_to!(Compact => Compact, Traced, Narrow, Ecu, Standard, LargeTokenProfile);
impl_widens_to!(Traced => Traced, Narrow, Ecu, Standard, LargeTokenProfile);
impl_widens_to!(Narrow => Narrow, Ecu, Standard, LargeTokenProfile);
impl_widens_to!(Ecu => Ecu, Standard, LargeTokenProfile);
impl_widens_to!(Standard => Standard, LargeTokenProfile);
impl_widens_to!(LargeTokenProfile => LargeTokenProfile);

/// Infallibly copy narrower `src` attributes into wider `dst` storage in place (`O(1)` stack).
pub fn widen_attributes_into<Src, Dst>(src: &Src::Attributes, dst: &mut Dst::Attributes)
where
    Src: HeaderProfile + WidensTo<Dst>,
    Dst: HeaderProfile,
{
    let view = Src::as_attributes_ref(src);
    let _ = Dst::copy_attributes_from_ref(dst, &view);
}

/// Infallibly copy narrower `src` frame metadata into wider `dst` storage in place (`O(1)` stack).
pub fn widen_frame_into<Src, Dst>(src: &Src::FrameMeta, dst: &mut Dst::FrameMeta)
where
    Src: HeaderProfile + WidensTo<Dst>,
    Dst: HeaderProfile,
{
    let view = Src::as_frame_ref(src);
    let _ = Dst::copy_frame_from_ref(dst, &view);
}

macro_rules! define_profile_mod {
    ($mod_name:ident, $marker:ident, $tok:expr, $trc:expr, $doc:literal) => {
        #[doc = $doc]
        pub mod $mod_name {
            /// Inline credential token buffer capacity in bytes.
            pub const TOKEN_CAP: usize = $tok;
            /// Inline W3C traceparent buffer capacity in bytes.
            pub const TRACE_CAP: usize = $trc;
            /// Zero-sized [`super::HeaderProfile`] marker for this profile.
            pub type Profile = super::$marker;
            /// Owned message attributes for this capacity profile.
            pub type Attributes = crate::attributes::UAttributes<TOKEN_CAP, TRACE_CAP>;
            /// Owned frame metadata for this capacity profile.
            pub type FrameMeta = crate::frame::FrameMeta<TOKEN_CAP, TRACE_CAP>;
            /// Inline token buffer for this capacity profile.
            pub type TokenBuf = crate::attributes::TokenBuf<TOKEN_CAP>;
            /// Inline traceparent buffer for this capacity profile.
            pub type TraceParent = crate::attributes::TraceParent<TRACE_CAP>;
            /// In-process loopback transport for this capacity profile.
            pub type Loopback<const SLOTS: usize, const MTU: usize> =
                crate::loopback::Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>;
            /// Loopback transport sized for 1500-byte Ethernet payloads.
            pub type EthernetLoopback<const SLOTS: usize> = Loopback<SLOTS, 1500>;
        }
    };
}

define_profile_mod!(
    compact,
    Compact,
    0,
    0,
    "Compact profile: no inline token or traceparent (`0` / `0` B)."
);
define_profile_mod!(
    traced,
    Traced,
    0,
    55,
    "Traced profile: no inline token, exact version `00` W3C traceparent (`0` / `55` B)."
);
define_profile_mod!(
    narrow,
    Narrow,
    256,
    128,
    "Negotiated narrow profile: small inline token and extended traceparent (`256` / `128` B)."
);
define_profile_mod!(
    ecu,
    Ecu,
    512,
    128,
    "ECU profile: compact inline credentials and extended traceparent (`512` / `128` B)."
);
define_profile_mod!(
    standard,
    Standard,
    2048,
    128,
    "Standard profile: typical signed JWT bearer token and extended traceparent (`2048` / `128` B)."
);
define_profile_mod!(
    large_token,
    LargeTokenProfile,
    4096,
    128,
    "Large-token profile: extended credential buffer and traceparent (`4096` / `128` B)."
);

/// Compact profile: neither inline token nor traceparent storage (`0` / `0` B).
pub type CompactAttributes = compact::Attributes;
/// Compact frame metadata (`0` / `0` B).
pub type CompactFrame = compact::FrameMeta;
/// Compact loopback bus (`0` / `0` B). Use `CompactBus<SLOTS, 1500>` for tokenless Ethernet.
pub type CompactBus<const SLOTS: usize, const MTU: usize> = compact::Loopback<SLOTS, MTU>;

/// Traced profile: no inline token, exact version `00` W3C traceparent (`0` / `55` B).
pub type TracedAttributes = traced::Attributes;
/// Traced frame metadata (`0` / `55` B).
pub type TracedFrame = traced::FrameMeta;
/// Traced loopback bus (`0` / `55` B).
pub type TracedBus<const SLOTS: usize, const MTU: usize> = traced::Loopback<SLOTS, MTU>;
/// Exact version `00` W3C traceparent buffer (`55` B).
pub type TracedTraceParent = traced::TraceParent;

/// Negotiated narrow profile (`256` / `128` B).
pub type NarrowAttributes = narrow::Attributes;
/// Negotiated narrow frame metadata (`256` / `128` B).
pub type NarrowFrame = narrow::FrameMeta;
/// Negotiated narrow loopback bus (`256` / `128` B).
pub type NarrowBus<const SLOTS: usize, const MTU: usize> = narrow::Loopback<SLOTS, MTU>;
/// Negotiated narrow token buffer (`256` B).
pub type NarrowToken = narrow::TokenBuf;
/// Negotiated narrow traceparent buffer (`128` B).
pub type NarrowTraceParent = narrow::TraceParent;

/// ECU profile: compact inline credentials and extended traceparent (`512` / `128` B).
pub type EcuAttributes = ecu::Attributes;
/// ECU frame metadata (`512` / `128` B).
pub type EcuFrame = ecu::FrameMeta;
/// ECU loopback bus (`512` / `128` B).
pub type EcuBus<const SLOTS: usize, const MTU: usize> = ecu::Loopback<SLOTS, MTU>;
/// ECU token buffer (`512` B).
pub type EcuToken = ecu::TokenBuf;
/// ECU traceparent buffer (`128` B).
pub type EcuTraceParent = ecu::TraceParent;
/// ECU loopback bus sized for 1500-byte Ethernet payloads (`512` / `128` B).
pub type EcuEthernetBus<const SLOTS: usize> = ecu::EthernetLoopback<SLOTS>;

/// Standard profile: typical signed JWT bearer token and extended traceparent (`2048` / `128` B).
pub type StandardAttributes = standard::Attributes;
/// Standard frame metadata (`2048` / `128` B).
pub type StandardFrame = standard::FrameMeta;
/// Standard loopback bus (`2048` / `128` B).
pub type StandardBus<const SLOTS: usize, const MTU: usize> = standard::Loopback<SLOTS, MTU>;
/// Standard token buffer (`2048` B).
pub type StandardToken = standard::TokenBuf;
/// Standard traceparent buffer (`128` B).
pub type StandardTraceParent = standard::TraceParent;
/// Standard loopback bus sized for 1500-byte Ethernet payloads (`2048` / `128` B).
pub type StandardEthernetBus<const SLOTS: usize> = standard::EthernetLoopback<SLOTS>;

/// Large-token profile: extended credential buffer and traceparent (`4096` / `128` B).
pub type LargeTokenAttributes = large_token::Attributes;
/// Large-token frame metadata (`4096` / `128` B).
pub type LargeTokenFrame = large_token::FrameMeta;
/// Large-token loopback bus (`4096` / `128` B).
pub type LargeTokenBus<const SLOTS: usize, const MTU: usize> = large_token::Loopback<SLOTS, MTU>;
/// Large token buffer (`4096` B).
pub type LargeToken = large_token::TokenBuf;
/// Large-token traceparent buffer (`128` B).
pub type LargeTokenTraceParent = large_token::TraceParent;
