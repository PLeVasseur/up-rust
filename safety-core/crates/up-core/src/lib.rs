// SPDX-License-Identifier: Apache-2.0
//! Allocation-free, wire-format-agnostic uProtocol primitives.
//!
//! `up-core` is the safety core of `up-rust`. It is `#![no_std]`, forbids
//! `unsafe` code, has no dependencies and defines no wire format: Protobuf and
//! other codecs live in separate wire crates.
//!
//! * [`status`]: the canonical [`UCode`] values, the open signed
//!   [`UStatusCode`], the never-success [`RefusalCode`] and the borrowed
//!   [`UStatus`] carrier.
//! * [`hex`]: checked hexadecimal digits, bytes and fields over ASCII bytes,
//!   with the [`HexError`] refusal type.
//! * [`uuid`]: RFC 9562 [`UUID`] values with hyphenated text, the
//!   [`UuidError`] refusal type, UUIDv7 fields ([`UuidV7State`]) and the
//!   move-only monotonic [`UuidIssuer`].
//! * [`uri`]: uProtocol addresses ([`UUri`]) with a validated
//!   [`AuthorityName`] and [`EntityId`], the borrowed [`UUriRef`], URI text
//!   parsing and canonical rendering into a [`UriTextBuf`], the
//!   [`UUriError`] refusal type and wildcard pattern matching
//!   ([`UUri::matches`], [`UUri::checked_match`]).
//!
//! The coverage inventory identifies the extracted functions and their Lean 4
//! postconditions against the pinned `UPProtocol.Spec` (`Spec/Prelude.lean`,
//! `Spec/Basics/Status.lean`, `Spec/Basics/Hex.lean`, `Spec/Basics/UUID.lean`,
//! `Spec/Basics/UUri.lean` and the domain `UStatus` of
//! `Spec/Basics/Proto.lean`).
//!
//! Every public type implements `Debug`, [`UUID`] implements `Display` as its
//! hyphenated text and [`UUri`] as its URI text, except under `--cfg charon`.
//! So `core::fmt` never enters the extracted proof model, while tests and
//! shells still get `assert_eq!`, `{:?}` and `{}`. The other traits only
//! callers use (`Error`, `Hash` and the ordering of addresses) are compiled
//! out there too; tests cover them.
//!
//! # Examples
//!
//! Address a topic, then filter it:
//!
//! ```
//! use up_core::{AuthorityName, EntityId, UUri, UUriError};
//!
//! let topic = UUri::new(AuthorityName::empty(), EntityId::from_parts(0x10A, 2), 1, 0x8001)?;
//! assert_eq!(topic.to_string(), "up:/10A/2/1/8001");
//! assert_eq!("/10A/2/1/8001".parse::<UUri>()?, topic);
//! assert!(UUri::any().checked_match(&topic)?);
//! # Ok::<(), UUriError>(())
//! ```
//!
//! Report a status and read hexadecimal text:
//!
//! ```
//! use up_core::{hex, HexError, UCode, UStatus};
//!
//! let status = UStatus::with_message(UCode::NotFound, "no such entity");
//! assert!(!status.is_ok());
//! assert_eq!(status.canonical_code(), Some(UCode::NotFound));
//! assert_eq!(status.into_result(), Err(status));
//!
//! assert_eq!(hex::decode_u16(b"fFfF"), Ok(0xffff));
//! assert_eq!(hex::decode_u16(b"12x"), Err(HexError::InvalidDigit));
//! ```
#![no_std]
#![forbid(unsafe_code)]
// The `Debug` impls are compiled out for Charon, so the lint must be too.
#![cfg_attr(not(charon), deny(missing_debug_implementations))]

pub mod hex;
pub mod status;
pub mod uri;
pub mod uuid;

pub use hex::HexError;
pub use status::{RefusalCode, UCode, UStatus, UStatusCode};
pub use uri::{AuthorityName, EntityId, UUri, UUriError, UUriRef, UriTextBuf};
pub use uuid::{UuidError, UuidIssuer, UuidV7State, UUID};
