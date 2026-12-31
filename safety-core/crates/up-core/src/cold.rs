// SPDX-License-Identifier: Apache-2.0
//! Equality-consistent `Hash` and `Default` implementations compiled out under
//! `--cfg charon`.

use crate::hex::HexError;
use crate::status::{FaultClass, NonZeroStatusCode, RefusalCode, UCode, UStatus, UStatusCode};
use crate::uuid::{UuidError, UUID};
use core::hash::{Hash, Hasher};

impl Hash for FaultClass {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_u8().hash(state);
    }
}

impl Hash for NonZeroStatusCode {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.raw_code().hash(state);
    }
}

impl Hash for HexError {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        core::mem::discriminant(self).hash(state);
    }
}

impl Hash for UCode {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.to_i32().hash(state);
    }
}

impl Hash for UStatusCode {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.raw_code().hash(state);
    }
}

impl Hash for RefusalCode {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.code().hash(state);
    }
}

impl Hash for UStatus<'_> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.code().hash(state);
        self.message().hash(state);
        self.details().hash(state);
    }
}

impl Default for UStatus<'_> {
    #[inline]
    fn default() -> Self {
        UStatus::success()
    }
}

impl Hash for UUID {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_u128().hash(state);
    }
}

impl Hash for UuidError {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        core::mem::discriminant(self).hash(state);
    }
}
