// SPDX-License-Identifier: Apache-2.0
//! `#![forbid(unsafe_code)]` RAII volatile scrubbing guards for bare-metal buffers and `up-core`
//! headers.
//!
//! `up-core` stays `#![forbid(unsafe_code)]` and drop-free for formal extraction. This module
//! supplies zero-allocation RAII volatile scrubbers in `up-binding-core`:
//!
//! * [`ZeroizeOnDrop<'a, T>`] wraps an in-place `&'a mut T` with `0 B` wrapper overhead and
//!   unconditionally executes volatile erasure on normal return, `?` early return, or unwind.
//! * [`ScrubRef<'a, T>`] wraps an in-place `&'a mut T` (for example, `.bss` `StaticOnce` storage)
//!   with `0 B` stack copy of `T` and scrubs on drop unless explicitly disarmed with
//!   [`ScrubRef::disarm`].
//! * [`Scrubbing<T>`] owns a small value (`size_of::<T>() <= MAX_STACK_SCRUB_BYTES`, enforced at
//!   compile time) and unconditionally scrubs it on [`Drop`].
#![forbid(unsafe_code)]

use core::fmt;
use core::mem::size_of;
use core::ops::{Deref, DerefMut};
use up_core::attributes::{TokenBuf, TraceParent};
use up_core::loopback::Loopback;
use up_core::uuid::{SafetyIdIssuer, SafetySeed74};
use up_core::{FrameMeta, UAttributes};

/// Maximum owned value size (`512 B`) permitted in by-value [`Scrubbing<T>`].
///
/// Larger profiles (`EcuFrame`, `StandardFrame`, `LargeTokenFrame`) must be held in stationary
/// storage (such as `.bss` `StaticOnce`) and guarded with [`ScrubRef`] or [`ZeroizeOnDrop`] to
/// stay well within bare-metal stack budgets.
pub const MAX_STACK_SCRUB_BYTES: usize = 512;

/// Value whose sensitive bytes can be scrubbed in place without allocation.
pub trait Clearable {
    /// Overwrite sensitive contents in place (via volatile stores for secret-bearing values).
    fn clear_scrub(&mut self);
}

impl<const CAP: usize> Clearable for crate::Snapshot<CAP> {
    fn clear_scrub(&mut self) {
        let _ = self.capture(None);
    }
}

impl Clearable for [u8] {
    #[inline]
    fn clear_scrub(&mut self) {
        crate::uninit::volatile_zero(self);
    }
}

impl<const N: usize> Clearable for [u8; N] {
    #[inline]
    fn clear_scrub(&mut self) {
        crate::uninit::volatile_zero(self.as_mut_slice());
    }
}

impl<const N: usize> Clearable for TokenBuf<N> {
    #[inline]
    fn clear_scrub(&mut self) {
        crate::uninit::volatile_zero_typed(self);
    }
}

impl<const N: usize> Clearable for TraceParent<N> {
    #[inline]
    fn clear_scrub(&mut self) {
        crate::uninit::volatile_zero_typed(self);
    }
}

impl Clearable for SafetySeed74 {
    #[inline]
    fn clear_scrub(&mut self) {
        crate::uninit::volatile_zero_typed(self);
    }
}

impl Clearable for SafetyIdIssuer {
    #[inline]
    fn clear_scrub(&mut self) {
        // Word-wide volatile erasure zeroes every byte (including seed bits and struct padding)
        // with `0 B` stack copy, then `clear()` latches permanent `exhausted = true`.
        crate::uninit::volatile_zero_typed(self);
        self.clear();
    }
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> Clearable
    for UAttributes<TOKEN_CAP, TRACE_CAP>
{
    #[inline]
    fn clear_scrub(&mut self) {
        crate::uninit::volatile_zero_typed(self);
    }
}

impl<const TOKEN_CAP: usize, const TRACE_CAP: usize> Clearable for FrameMeta<TOKEN_CAP, TRACE_CAP> {
    #[inline]
    fn clear_scrub(&mut self) {
        crate::uninit::volatile_zero_typed(self);
    }
}

impl<const SLOTS: usize, const MTU: usize, const TOKEN_CAP: usize, const TRACE_CAP: usize> Clearable
    for Loopback<SLOTS, MTU, TOKEN_CAP, TRACE_CAP>
{
    #[inline]
    fn clear_scrub(&mut self) {
        // Word-wide volatile erasure wipes every payload slot, inline metadata token/traceparent,
        // route URI, and padding byte back to the pristine `.bss` state (`TransportOrigin(0)`).
        crate::uninit::volatile_zero_typed(self);
    }
}

/// Zero-overhead, non-disarmable RAII guard that unconditionally volatile-zeroizes `&'a mut T`
/// on [`Drop`] (normal return, `?` early return, or unwind).
///
/// Designed for `up-core`'s `#![forbid(unsafe_code)]`, drop-free secret types (`TokenBuf`,
/// `SafetySeed74`, `SafetyIdIssuer`, `UAttributes`, `FrameMeta`) and raw byte buffers without
/// adding `unsafe` or external dependencies to `up-core`.
///
/// ```
/// use up_binding_core::ZeroizeOnDrop;
/// use up_core::attributes::TokenBuf;
/// use up_core::uuid::SafetySeed74;
///
/// let mut token = TokenBuf::<16>::from_bytes(b"0123456789abcdef")?;
/// let mut seed = SafetySeed74::from_be_bytes([0xFF; 10]);
/// {
///     let tok_guard = ZeroizeOnDrop::new(&mut token);
///     let seed_guard = ZeroizeOnDrop::new(&mut seed);
///     assert_eq!(tok_guard.expose_secret(), b"0123456789abcdef");
///     assert_ne!(seed_guard.low_bits(), 0);
/// }
/// assert!(token.is_empty());
/// assert_eq!(seed.to_be_bytes(), [0u8; 10]);
/// # Ok::<(), up_core::attributes::UAttributesError>(())
/// ```
#[must_use = "dropping ZeroizeOnDrop immediately volatile-zeroizes the borrowed value"]
#[repr(transparent)]
pub struct ZeroizeOnDrop<'a, T: ?Sized + Clearable> {
    target: &'a mut T,
}

impl<'a, T: ?Sized + Clearable> ZeroizeOnDrop<'a, T> {
    /// Wrap `target` so it is unconditionally volatile-scrubbed when this guard drops.
    #[inline]
    pub fn new(target: &'a mut T) -> Self {
        Self { target }
    }
}

impl<T: ?Sized + Clearable> Deref for ZeroizeOnDrop<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.target
    }
}

impl<T: ?Sized + Clearable> DerefMut for ZeroizeOnDrop<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.target
    }
}

impl<T: ?Sized + Clearable> AsRef<T> for ZeroizeOnDrop<'_, T> {
    #[inline]
    fn as_ref(&self) -> &T {
        self.target
    }
}

impl<T: ?Sized + Clearable> AsMut<T> for ZeroizeOnDrop<'_, T> {
    #[inline]
    fn as_mut(&mut self) -> &mut T {
        self.target
    }
}

impl<T: ?Sized + Clearable> Drop for ZeroizeOnDrop<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.target.clear_scrub();
    }
}

impl<T: ?Sized + Clearable> fmt::Debug for ZeroizeOnDrop<'_, T> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZeroizeOnDrop").finish_non_exhaustive()
    }
}

/// Borrowed RAII scrubbing guard (`0 B` stack copy of `T`, `0` `mem::forget`).
///
/// Scrubs `target` via [`Clearable::clear_scrub`] when dropped unless [`Self::disarm`] was called.
/// Under `panic = "abort"`, destructors execute on every normal return and `?` early return;
/// aborting traps rely on reset-handler SRAM zeroization or hardware fault quarantine.
///
/// ```
/// use up_binding_core::ScrubRef;
///
/// let mut secret = *b"bearer-token";
/// {
///     let guard = ScrubRef::new(&mut secret);
///     assert!(guard.is_armed());
///     assert_eq!(&*guard, b"bearer-token");
/// }
/// assert_eq!(secret, [0u8; 12]);
///
/// let mut committed = *b"keep-me!";
/// {
///     let mut guard = ScrubRef::new(&mut committed);
///     guard.disarm();
///     assert!(!guard.is_armed());
/// }
/// assert_eq!(&committed, b"keep-me!");
/// ```
#[must_use = "dropping ScrubRef immediately scrubs the borrowed value"]
pub struct ScrubRef<'a, T: ?Sized + Clearable> {
    target: &'a mut T,
    armed: bool,
}

impl<'a, T: ?Sized + Clearable> ScrubRef<'a, T> {
    /// Wrap `target` in an armed scrubbing guard.
    #[inline]
    pub fn new(target: &'a mut T) -> Self {
        Self {
            target,
            armed: true,
        }
    }

    /// Whether dropping this guard will scrub the borrowed value.
    #[must_use]
    #[inline]
    pub const fn is_armed(&self) -> bool {
        self.armed
    }

    /// Disarm automatic scrubbing on drop (for example, once a write has committed cleanly).
    #[inline]
    pub fn disarm(&mut self) {
        self.armed = false;
    }

    /// Re-arm automatic scrubbing on drop after an earlier [`Self::disarm`].
    #[inline]
    pub fn rearm(&mut self) {
        self.armed = true;
    }
}

impl<T: ?Sized + Clearable> Deref for ScrubRef<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.target
    }
}

impl<T: ?Sized + Clearable> DerefMut for ScrubRef<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.target
    }
}

impl<T: ?Sized + Clearable> AsRef<T> for ScrubRef<'_, T> {
    #[inline]
    fn as_ref(&self) -> &T {
        self.target
    }
}

impl<T: ?Sized + Clearable> AsMut<T> for ScrubRef<'_, T> {
    #[inline]
    fn as_mut(&mut self) -> &mut T {
        self.target
    }
}

impl<T: ?Sized + Clearable> Drop for ScrubRef<'_, T> {
    #[inline]
    fn drop(&mut self) {
        if self.armed {
            self.target.clear_scrub();
        }
    }
}

impl<T: ?Sized + Clearable> fmt::Debug for ScrubRef<'_, T> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScrubRef")
            .field("armed", &self.armed)
            .finish_non_exhaustive()
    }
}

/// Owned RAII scrubbing guard restricted at compile time to types `<= 512 B`
/// ([`MAX_STACK_SCRUB_BYTES`]).
///
/// Unconditionally scrubs the owned value on [`Drop`] with `0 B` wrapper size overhead (all-zero
/// values placed in `static` stay in `.bss` with `0 B .data`). For larger types such as
/// [`up_core::profiles::EcuFrame`], [`up_core::profiles::StandardFrame`], or
/// [`up_core::profiles::LargeTokenFrame`], place the value in stationary storage (e.g.,
/// `StaticOnce`) and guard borrows with [`ScrubRef`] or [`ZeroizeOnDrop`].
///
/// ```
/// use up_binding_core::Scrubbing;
/// use up_core::attributes::TokenBuf;
///
/// let mut tok = Scrubbing::new(TokenBuf::<64>::from_bytes(b"session-key")?);
/// assert_eq!(tok.expose_secret(), b"session-key");
/// tok.scrub_now();
/// assert!(tok.expose_secret().is_empty());
/// # Ok::<(), up_core::attributes::UAttributesError>(())
/// ```
///
/// ```compile_fail,E0080
/// use up_binding_core::Scrubbing;
///
/// let _too_large = Scrubbing::new([0u8; 513]);
/// ```
///
/// ```compile_fail,E0080
/// use up_binding_core::Scrubbing;
/// use up_core::profiles::StandardFrame;
///
/// let _stack_bomb = Scrubbing::new(StandardFrame::empty_raw());
/// ```
#[must_use = "dropping Scrubbing immediately scrubs the owned value"]
#[repr(transparent)]
pub struct Scrubbing<T: Clearable> {
    value: T,
}

impl<T: Clearable> Scrubbing<T> {
    const STACK_BOUND_OK: () = assert!(
        size_of::<T>() <= MAX_STACK_SCRUB_BYTES,
        "Scrubbing<T> is limited to types <= 512 bytes; use ScrubRef or ZeroizeOnDrop over static storage for larger types"
    );

    /// Take ownership of `value` and guarantee scrubbing on drop.
    ///
    /// Fails to compile if `size_of::<T>() > MAX_STACK_SCRUB_BYTES` (`512 B`).
    #[inline]
    pub const fn new(value: T) -> Self {
        let () = Self::STACK_BOUND_OK;
        Self { value }
    }

    /// Scrub the owned value immediately while keeping the guard alive.
    #[inline]
    pub fn scrub_now(&mut self) {
        self.value.clear_scrub();
    }
}

impl<T: Clearable> Deref for Scrubbing<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T: Clearable> DerefMut for Scrubbing<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}

impl<T: Clearable> AsRef<T> for Scrubbing<T> {
    #[inline]
    fn as_ref(&self) -> &T {
        &self.value
    }
}

impl<T: Clearable> AsMut<T> for Scrubbing<T> {
    #[inline]
    fn as_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: Clearable> Drop for Scrubbing<T> {
    #[inline]
    fn drop(&mut self) {
        self.value.clear_scrub();
    }
}

impl<T: Clearable> fmt::Debug for Scrubbing<T> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scrubbing")
            .field("size", &size_of::<T>())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::panic::AssertUnwindSafe;
    use up_core::frame::{AdmissionPath, TransportOrigin};
    use up_core::profiles::{EcuAttributes, EcuFrame, LargeTokenAttributes, LargeTokenFrame};
    use up_core::time::EpochMs;
    use up_core::{
        EncodingId, RouteDirection, RouteSetup, RouteSpec, TopicAddress, Tx, UAttributesRef, UCode,
        UMessage, UUri, WireFormatId, UUID,
    };

    #[test]
    fn zeroize_on_drop_wipes_on_normal_early_return_and_unwind() {
        fn early_err(
            token: &mut TokenBuf<16>,
            seed: &mut SafetySeed74,
            trace: &mut TraceParent<64>,
        ) -> Result<(), UCode> {
            let tok_g = ZeroizeOnDrop::new(token);
            let seed_g = ZeroizeOnDrop::new(seed);
            let trace_g = ZeroizeOnDrop::new(trace);
            assert_eq!(tok_g.expose_secret(), b"0123456789abcdef");
            assert_ne!(seed_g.low_bits(), 0);
            assert!(!trace_g.is_empty());
            assert!(!std::format!("{tok_g:?}").contains("01234567"));
            Err(UCode::PermissionDenied)?;
            Ok(())
        }

        assert_eq!(
            size_of::<ZeroizeOnDrop<'_, TokenBuf<16>>>(),
            size_of::<&mut TokenBuf<16>>()
        );
        let mut token = TokenBuf::<16>::from_bytes(b"0123456789abcdef").expect("fits");
        let mut seed = SafetySeed74::from_be_bytes([0xFF; 10]);
        let mut trace = TraceParent::<64>::from_bytes(
            b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        )
        .expect("trace");
        assert_eq!(
            early_err(&mut token, &mut seed, &mut trace),
            Err(UCode::PermissionDenied)
        );
        assert!(token.is_empty());
        assert_eq!(seed.to_be_bytes(), [0u8; 10]);
        assert!(trace.is_empty());

        let mut buf = *b"volatile-secret!";
        let unwound = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut guard = ZeroizeOnDrop::new(&mut buf[..]);
            guard[0] = b'Z';
            std::panic::resume_unwind(std::boxed::Box::new(()));
        }));
        assert!(unwound.is_err());
        assert_eq!(buf, [0u8; 16]);
    }

    #[test]
    fn scrub_ref_wipes_on_normal_early_return_and_unwind_and_skips_when_disarmed() {
        fn early_err(buf: &mut [u8; 16]) -> Result<(), UCode> {
            let mut guard = ScrubRef::new(buf);
            guard[..4].copy_from_slice(b"AUTH");
            Err(UCode::PermissionDenied)?;
            guard.disarm();
            Ok(())
        }

        let mut buf = [0xAAu8; 16];
        assert_eq!(early_err(&mut buf), Err(UCode::PermissionDenied));
        assert_eq!(buf, [0u8; 16]);

        let mut slice_buf = *b"secret-payload!!";
        let unwound = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut guard = ScrubRef::new(&mut slice_buf[..]);
            assert_eq!(&*guard, b"secret-payload!!");
            guard[0] = b'X';
            std::panic::resume_unwind(std::boxed::Box::new(()));
        }));
        assert!(unwound.is_err());
        assert_eq!(slice_buf, [0u8; 16]);

        let mut kept = *b"committed";
        {
            let mut guard = ScrubRef::new(&mut kept);
            guard.disarm();
            assert!(!guard.is_armed());
        }
        assert_eq!(&kept, b"committed");

        {
            let mut guard = ScrubRef::new(&mut kept);
            guard.disarm();
            guard.rearm();
            assert!(guard.is_armed());
        }
        assert_eq!(kept, [0u8; 9]);
    }

    #[test]
    fn scrub_ref_clears_token_attributes_and_frame_meta() {
        let mut token = TokenBuf::<32>::from_bytes(b"top-secret").expect("fits");
        {
            let guard = ScrubRef::new(&mut token);
            assert_eq!(guard.expose_secret(), b"top-secret");
            assert!(!std::format!("{guard:?}").contains("top-secret"));
        }
        assert!(token.expose_secret().is_empty());

        let topic: UUri = "/10AB/1/1/8001".parse().expect("valid uri");
        let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
        let mut view =
            UAttributesRef::publish(id, TopicAddress::new(&topic).expect("topic")).expect("pub");
        view.encoding = Some(EncodingId(1));
        view.token = Some(b"cred-token");

        let mut attrs = EcuAttributes::from_ref(&view).expect("attrs");
        {
            let guard = ScrubRef::new(&mut attrs);
            assert_eq!(guard.expose_token(), Some(&b"cred-token"[..]));
        }
        assert_eq!(attrs, EcuAttributes::empty_raw());

        let mut frame = EcuFrame::for_len(&view, Some(8), WireFormatId(2)).expect("frame");
        {
            let guard = ScrubRef::new(&mut frame);
            assert_eq!(guard.attributes().expose_token(), Some(&b"cred-token"[..]));
        }
        assert_eq!(frame, EcuFrame::empty_raw());
    }

    #[test]
    fn scrubbing_owns_small_values_and_scrubs_on_drop_and_unwind() {
        let mut token = Scrubbing::new(TokenBuf::<64>::from_bytes(b"owned-secret").expect("fits"));
        assert_eq!(size_of::<Scrubbing<[u8; 64]>>(), 64);
        assert_eq!(size_of::<Scrubbing<[u8; 512]>>(), 512);
        assert!(!std::format!("{token:?}").contains("owned-secret"));
        assert_eq!(token.expose_secret(), b"owned-secret");
        token.scrub_now();
        assert!(token.expose_secret().is_empty());
        drop(token);

        struct Tracked<'a> {
            bytes: [u8; 8],
            wiped: &'a core::cell::Cell<bool>,
        }
        impl Clearable for Tracked<'_> {
            fn clear_scrub(&mut self) {
                self.bytes.clear_scrub();
                self.wiped.set(true);
            }
        }

        let wiped = core::cell::Cell::new(false);
        let unwound = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = Scrubbing::new(Tracked {
                bytes: *b"12345678",
                wiped: &wiped,
            });
            std::panic::resume_unwind(std::boxed::Box::new(()));
        }));
        assert!(unwound.is_err());
        assert!(wiped.get());
    }

    #[test]
    fn scrub_guards_clear_safety_seed_and_issuer_on_drop_and_unwind() {
        let raw_seed = [0x02, 0xA5, 0xF0, 0x0D, 0x11, 0x22, 0x33, 0x44, 0x55, 0xF1];
        let mut seed = SafetySeed74::from_be_bytes(raw_seed);
        {
            let guard = ScrubRef::new(&mut seed);
            assert_eq!(guard.to_be_bytes(), raw_seed);
            assert!(!std::format!("{guard:?}").contains("F00D"));
        }
        assert_eq!(seed.to_be_bytes(), [0u8; 10]);

        let mut owned_seed = Scrubbing::new(SafetySeed74::from_be_bytes(raw_seed));
        owned_seed.scrub_now();
        assert_eq!(owned_seed.to_be_bytes(), [0u8; 10]);
        drop(owned_seed);

        let mut issuer = SafetyIdIssuer::seed(
            9,
            SafetySeed74::from_be_bytes(raw_seed),
            EpochMs::from_millis(500),
        )
        .expect("valid issuer");
        let _ = issuer.next_id(Some(EpochMs::from_millis(501)));
        let unwound = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = ScrubRef::new(&mut issuer);
            std::panic::resume_unwind(std::boxed::Box::new(()));
        }));
        assert!(unwound.is_err());
        assert_eq!(issuer.route(), 0);
        assert_eq!(issuer.last_good_time(), EpochMs::ZERO);
        assert_eq!(issuer.sequence(), 0);
        assert_eq!(issuer.refusals(), 0);
        assert!(issuer.is_exhausted());
        assert!(issuer.next_id(Some(EpochMs::from_millis(502))).is_err());

        let mut owned_issuer = Scrubbing::new(
            SafetyIdIssuer::seed(
                3,
                SafetySeed74::from_be_bytes(raw_seed),
                EpochMs::from_millis(100),
            )
            .expect("valid owned issuer"),
        );
        owned_issuer.scrub_now();
        assert_eq!(owned_issuer.route(), 0);
        assert_eq!(owned_issuer.last_good_time(), EpochMs::ZERO);
        assert!(owned_issuer.is_exhausted());
        drop(owned_issuer);
    }

    #[test]
    fn zeroize_on_drop_scrubs_large_profiles_and_loopback_in_place() {
        use up_core::time::TtlMs;
        use up_core::{MethodAddress, ReplyAddress};

        let caller: UUri = "/00AA/1/1/0".parse().expect("caller");
        let method: UUri = "/00BB/1/1/7".parse().expect("method");
        let id = UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001);
        let trace = b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let view = UAttributesRef::request(
            id,
            ReplyAddress::new(&caller).expect("reply"),
            MethodAddress::new(&method).expect("method"),
            TtlMs::SEC_5.as_millis(),
        )
        .expect("req")
        .with_encoding(EncodingId(1))
        .with_token(b"large-profile-bearer-secret")
        .with_traceparent(trace);

        let mut large_attrs = std::boxed::Box::new(LargeTokenAttributes::EMPTY);
        large_attrs.copy_from_raw_ref(&view).expect("fits large");
        {
            let guard = ZeroizeOnDrop::new(&mut *large_attrs);
            assert_eq!(
                guard.expose_token(),
                Some(&b"large-profile-bearer-secret"[..])
            );
        }
        assert_eq!(*large_attrs, LargeTokenAttributes::EMPTY);

        let mut large_frame = std::boxed::Box::new(LargeTokenFrame::EMPTY);
        large_frame
            .init_validated(&view, Some(16), WireFormatId(3))
            .expect("frame");
        {
            let guard = ZeroizeOnDrop::new(&mut *large_frame);
            assert_eq!(
                guard.attributes().expose_token(),
                Some(&b"large-profile-bearer-secret"[..])
            );
        }
        assert_eq!(*large_frame, LargeTokenFrame::EMPTY);

        let mut bus = std::boxed::Box::new(Loopback::<2, 32, 64, 64>::new(TransportOrigin(7)));
        let setup = RouteSetup::new(
            AdmissionPath::DirectTrustedSealed,
            RouteDirection::Bidirectional,
            8,
            32,
        )
        .expect("setup");
        let route = bus
            .prepare_tx(
                RouteSpec::new(&caller, Some(&method), WireFormatId(1)),
                setup,
            )
            .expect("route");
        let msg = UMessage::request(
            id,
            ReplyAddress::new(&caller).expect("reply"),
            MethodAddress::new(&method).expect("method"),
            TtlMs::SEC_5,
        )
        .expect("msg")
        .with_token(b"loopback-secret-token")
        .with_traceparent(trace)
        .with_payload(EncodingId(1), b"secret-payload");
        bus.send(route, &msg, WireFormatId(1)).expect("send");
        assert_eq!(bus.free_slots(), 1);
        {
            let guard = ZeroizeOnDrop::new(&mut *bus);
            assert_eq!(guard.origin(), TransportOrigin(7));
        }
        assert!(bus.is_pristine());
        assert_eq!(bus.origin(), TransportOrigin(0));
        assert_eq!(bus.free_slots(), 2);
        assert!(bus.verify_free_slots_wiped());
    }
}
