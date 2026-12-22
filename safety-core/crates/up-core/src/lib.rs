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
//!
//! Every public function is extracted with Charon and Aeneas and proved in
//! Lean 4 against the pinned `UPProtocol.Spec` (`Spec/Prelude.lean`,
//! `Spec/Basics/Status.lean`, `Spec/Basics/Hex.lean`, `Spec/Basics/UUID.lean`
//! and the domain `UStatus` of `Spec/Basics/Proto.lean`).
//!
//! `Debug` is derived for every public type, and [`UUID`] implements
//! `Display` as its hyphenated text, except under `--cfg charon`, so
//! `core::fmt` never enters the extracted proof model while tests and shells
//! still get `assert_eq!`, `{:?}` and `{}`.
//!
//! # Example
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

pub mod hex;
pub mod status;
pub mod uuid;

pub use hex::HexError;
pub use status::{RefusalCode, UCode, UStatus, UStatusCode};
pub use uuid::{UuidError, UuidIssuer, UuidV7State, UUID};
