// SPDX-License-Identifier: Apache-2.0
//! Equality-consistent `Hash` implementations for types with handwritten `PartialEq`.

use crate::{HexError, RefusalCode, UCode, UStatusCode, UuidError, UUID};
use core::hash::{Hash, Hasher};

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
