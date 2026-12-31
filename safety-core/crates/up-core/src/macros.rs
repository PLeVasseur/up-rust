// SPDX-License-Identifier: Apache-2.0
//! Zero-proof-delta compile-time domain literal macros.
//!
//! Every macro here expands to a `const { ... }` block delegating validation
//! to a proved `const fn` constructor in `up-core`. Invalid literals fail
//! during `cargo check` (`E0080`), while valid literals fold into `.rodata`
//! constants with zero runtime panic symbols.
//!
//! Inside Charon/Aeneas-extracted crates (`--cfg charon`), expression-position
//! `local_uuri_ref!`, `uuid_v7!`, and `route_setup!` extract cleanly, whereas
//! `local_uuri!` and `local_{topic,method,reply}!` evaluate to fixed-array or
//! `'static`-reference constants outside the current Aeneas fragment; extracted
//! crates should invoke the underlying `const fn` constructors directly.

/// Construct a compile-time-checked local [`crate::UUri`] (`const` or runtime).
///
/// Delegates to [`crate::UUri::local`] inside a `const { ... }` block. Fails
/// at compile time (`E0080`) if `instance_id == 0`.
///
/// Callers with `#![forbid(clippy::panic)]` can call [`crate::UUri::local`]
/// directly inside an explicit `const` `match` instead of this macro.
///
/// # Examples
///
/// ```
/// use up_core::{local_uuri, UUri};
///
/// const TOPIC: UUri = local_uuri!(0x10A, 2, 1, 0x8001);
/// assert!(TOPIC.is_valid() && TOPIC.is_event() && TOPIC.is_concrete());
/// ```
///
/// Zero `instance_id` is rejected at compile time:
///
/// ```compile_fail,E0080
/// use up_core::{local_uuri, UUri};
///
/// const BAD: UUri = local_uuri!(0x10A, 0, 1, 0x8001);
/// ```
#[macro_export]
macro_rules! local_uuri {
    ($type_id:expr, $instance_id:expr, $major:expr, $resource:expr $(,)?) => {
        const {
            #[allow(clippy::panic)]
            match $crate::uri::UUri::local($type_id, $instance_id, $major, $resource) {
                ::core::result::Result::Ok(uri) => uri,
                ::core::result::Result::Err(_) => {
                    ::core::panic!("invalid local UUri literal: entity instance_id must be nonzero")
                }
            }
        }
    };
}

/// Construct a compile-time-checked local [`crate::UUriRef<'static>`] for
/// compact `.rodata` route and filter tables.
///
/// Delegates to [`crate::UUriRef::local`] inside a `const { ... }` block.
/// Fails at compile time (`E0080`) if `instance_id == 0`.
///
/// # Examples
///
/// ```
/// use up_core::{local_uuri_ref, UUriRef};
///
/// const FILTER: UUriRef<'static> = local_uuri_ref!(0x10A, 0xFFFF, 1, 0x8001);
/// assert!(FILTER.is_valid());
/// assert_eq!(FILTER.uentity_type_id(), 0x10A);
/// ```
///
/// Zero `instance_id` is rejected at compile time:
///
/// ```compile_fail,E0080
/// use up_core::{local_uuri_ref, UUriRef};
///
/// const BAD: UUriRef<'static> = local_uuri_ref!(0x10A, 0, 1, 0x8001);
/// ```
#[macro_export]
macro_rules! local_uuri_ref {
    ($type_id:expr, $instance_id:expr, $major:expr, $resource:expr $(,)?) => {
        const {
            #[allow(clippy::panic)]
            match $crate::uri::UUriRef::local($type_id, $instance_id, $major, $resource) {
                ::core::result::Result::Ok(view) => view,
                ::core::result::Result::Err(_) => {
                    ::core::panic!(
                        "invalid local UUriRef literal: entity instance_id must be nonzero"
                    )
                }
            }
        }
    };
}

/// Construct a compile-time-checked local [`crate::TopicAddress<'static>`].
///
/// Delegates to [`crate::TopicAddress::local`] inside a `const { ... }`
/// block. Fails at compile time (`E0080`) if the URI is non-local, malformed,
/// wildcarded, or outside topic resource range `0x8000..=0xFFFE`.
///
/// # Examples
///
/// ```
/// use up_core::{local_topic, local_uuri, TopicAddress, UUri};
///
/// const TOPIC: UUri = local_uuri!(0x10A, 2, 1, 0x8001);
/// const ADDR: TopicAddress<'static> = local_topic!(&TOPIC);
/// assert_eq!(ADDR.uri().resource_id(), 0x8001);
/// ```
///
/// A non-topic resource is rejected at compile time:
///
/// ```compile_fail,E0080
/// use up_core::{local_topic, local_uuri, TopicAddress, UUri};
///
/// const METHOD: UUri = local_uuri!(0x10A, 2, 1, 0x0001);
/// const BAD: TopicAddress<'static> = local_topic!(&METHOD);
/// ```
#[macro_export]
macro_rules! local_topic {
    ($uri:expr $(,)?) => {
        const {
            #[allow(clippy::panic)]
            match $crate::attributes::TopicAddress::local($uri) {
                ::core::result::Result::Ok(addr) => addr,
                ::core::result::Result::Err($crate::attributes::EndpointError::Malformed(
                    $crate::uri::UUriError::ZeroInstanceId,
                )) => {
                    ::core::panic!("invalid local topic UUri: entity instance_id must be nonzero")
                }
                ::core::result::Result::Err($crate::attributes::EndpointError::Malformed(_)) => {
                    ::core::panic!("invalid local topic UUri: authority must be empty (local)")
                }
                ::core::result::Result::Err($crate::attributes::EndpointError::Wildcard) => {
                    ::core::panic!(
                        "invalid local topic UUri: wildcards are forbidden on concrete endpoints"
                    )
                }
                ::core::result::Result::Err(_) => {
                    ::core::panic!(
                        "invalid local topic UUri: resource_id must be in 0x8000..=0xFFFE"
                    )
                }
            }
        }
    };
}

/// Construct a compile-time-checked local [`crate::MethodAddress<'static>`].
///
/// Delegates to [`crate::MethodAddress::local`] inside a `const { ... }`
/// block. Fails at compile time (`E0080`) unless the URI is a concrete local
/// RPC method (`1..=0x7FFF`).
///
/// # Examples
///
/// ```
/// use up_core::{local_method, local_uuri, MethodAddress, UUri};
///
/// const METHOD: UUri = local_uuri!(0x10A, 2, 1, 0x0001);
/// const ADDR: MethodAddress<'static> = local_method!(&METHOD);
/// assert_eq!(ADDR.uri().resource_id(), 0x0001);
/// ```
///
/// A topic resource is rejected at compile time:
///
/// ```compile_fail,E0080
/// use up_core::{local_method, local_uuri, MethodAddress, UUri};
///
/// const TOPIC: UUri = local_uuri!(0x10A, 2, 1, 0x8001);
/// const BAD: MethodAddress<'static> = local_method!(&TOPIC);
/// ```
#[macro_export]
macro_rules! local_method {
    ($uri:expr $(,)?) => {
        const {
            #[allow(clippy::panic)]
            match $crate::attributes::MethodAddress::local($uri) {
                ::core::result::Result::Ok(addr) => addr,
                ::core::result::Result::Err($crate::attributes::EndpointError::Malformed(
                    $crate::uri::UUriError::ZeroInstanceId,
                )) => {
                    ::core::panic!("invalid local method UUri: entity instance_id must be nonzero")
                }
                ::core::result::Result::Err($crate::attributes::EndpointError::Malformed(_)) => {
                    ::core::panic!("invalid local method UUri: authority must be empty (local)")
                }
                ::core::result::Result::Err($crate::attributes::EndpointError::Wildcard) => {
                    ::core::panic!(
                        "invalid local method UUri: wildcards are forbidden on concrete endpoints"
                    )
                }
                ::core::result::Result::Err(_) => {
                    ::core::panic!("invalid local method UUri: resource_id must be in 1..=0x7FFF")
                }
            }
        }
    };
}

/// Construct a compile-time-checked local [`crate::ReplyAddress<'static>`].
///
/// Delegates to [`crate::ReplyAddress::local`] inside a `const { ... }`
/// block. Fails at compile time (`E0080`) unless the URI is a concrete local
/// reply endpoint (`resource_id == 0`).
///
/// # Examples
///
/// ```
/// use up_core::{local_reply, local_uuri, ReplyAddress, UUri};
///
/// const REPLY: UUri = local_uuri!(0x10A, 2, 1, 0);
/// const ADDR: ReplyAddress<'static> = local_reply!(&REPLY);
/// assert_eq!(ADDR.uri().resource_id(), 0);
/// ```
///
/// A nonzero resource is rejected at compile time:
///
/// ```compile_fail,E0080
/// use up_core::{local_reply, local_uuri, ReplyAddress, UUri};
///
/// const TOPIC: UUri = local_uuri!(0x10A, 2, 1, 0x8001);
/// const BAD: ReplyAddress<'static> = local_reply!(&TOPIC);
/// ```
#[macro_export]
macro_rules! local_reply {
    ($uri:expr $(,)?) => {
        const {
            #[allow(clippy::panic)]
            match $crate::attributes::ReplyAddress::local($uri) {
                ::core::result::Result::Ok(addr) => addr,
                ::core::result::Result::Err($crate::attributes::EndpointError::Malformed(
                    $crate::uri::UUriError::ZeroInstanceId,
                )) => {
                    ::core::panic!("invalid local reply UUri: entity instance_id must be nonzero")
                }
                ::core::result::Result::Err($crate::attributes::EndpointError::Malformed(_)) => {
                    ::core::panic!("invalid local reply UUri: authority must be empty (local)")
                }
                ::core::result::Result::Err($crate::attributes::EndpointError::Wildcard) => {
                    ::core::panic!(
                        "invalid local reply UUri: wildcards are forbidden on concrete endpoints"
                    )
                }
                ::core::result::Result::Err(_) => {
                    ::core::panic!("invalid local reply UUri: resource_id must be 0")
                }
            }
        }
    };
}

/// Construct a compile-time-checked RFC 9562 uProtocol UUIDv7 [`crate::UUID`].
///
/// Delegates to [`crate::UUID::parse_uprotocol_array`] inside a
/// `const { ... }` block. Fails at compile time (`E0080`) on misplaced
/// hyphens, non-hex digits, non-v7 version, or non-RFC-9562 variant.
///
/// # Examples
///
/// ```
/// use up_core::{uuid_v7, UUID};
///
/// const ID: UUID = uuid_v7!(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f");
/// assert!(ID.is_uprotocol());
/// assert_eq!(&ID.to_hyphenated(), b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f");
/// ```
///
/// A UUIDv4 literal is rejected at compile time:
///
/// ```compile_fail,E0080
/// use up_core::{uuid_v7, UUID};
///
/// const BAD: UUID = uuid_v7!(b"0190e4c3-1a2b-4c3d-8e4f-5a6b7c8d9e0f");
/// ```
///
/// A wrong variant literal is rejected at compile time:
///
/// ```compile_fail,E0080
/// use up_core::{uuid_v7, UUID};
///
/// const BAD: UUID = uuid_v7!(b"0190e4c3-1a2b-7c3d-ce4f-5a6b7c8d9e0f");
/// ```
#[macro_export]
macro_rules! uuid_v7 {
    ($text:expr $(,)?) => {
        const {
            #[allow(clippy::panic)]
            match $crate::uuid::UUID::parse_uprotocol_array($text) {
                ::core::result::Result::Ok(id) => id,
                ::core::result::Result::Err($crate::uuid::UuidError::MisplacedHyphen) => {
                    ::core::panic!("invalid UUID literal: misplaced hyphen (expected 8-4-4-4-12)")
                }
                ::core::result::Result::Err($crate::uuid::UuidError::InvalidDigit) => {
                    ::core::panic!("invalid UUID literal: non-hexadecimal digit")
                }
                ::core::result::Result::Err($crate::uuid::UuidError::WrongVersion) => {
                    ::core::panic!("invalid uProtocol UUID literal: version nibble must be 7")
                }
                ::core::result::Result::Err($crate::uuid::UuidError::WrongVariant) => {
                    ::core::panic!(
                        "invalid uProtocol UUID literal: variant must be RFC 9562 (0b10)"
                    )
                }
                ::core::result::Result::Err(_) => {
                    ::core::panic!("invalid uProtocol UUIDv7 literal")
                }
            }
        }
    };
}

/// Construct a compile-time-checked [`crate::RouteSetup`].
///
/// Delegates to [`crate::RouteSetup::new`] inside a `const { ... }` block.
/// Fails at compile time (`E0080`) if `align` is not a power of two in
/// `1..=4096`.
///
/// # Examples
///
/// ```
/// use up_core::{route_setup, RouteSetup};
///
/// const SETUP: RouteSetup = route_setup!(DirectTrustedSealed, SendOnly, 64, 1500);
/// assert_eq!((SETUP.align(), SETUP.max_payload_len()), (64, 1500));
/// ```
///
/// A non-power-of-two alignment is rejected at compile time:
///
/// ```compile_fail,E0080
/// use up_core::{route_setup, RouteSetup};
///
/// const BAD: RouteSetup = route_setup!(DirectTrustedSealed, SendOnly, 3, 1500);
/// ```
#[macro_export]
macro_rules! route_setup {
    ($path:ident, $dir:ident, $align:expr, $max_payload:expr $(,)?) => {
        const {
            #[allow(clippy::panic)]
            match $crate::frame::RouteSetup::new(
                $crate::frame::AdmissionPath::$path,
                $crate::frame::RouteDirection::$dir,
                $align,
                $max_payload,
            ) {
                ::core::result::Result::Ok(setup) => setup,
                ::core::result::Result::Err(_) => {
                    ::core::panic!(
                        "invalid RouteSetup literal: align must be a power of two in 1..=4096"
                    )
                }
            }
        }
    };
}
