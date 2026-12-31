// SPDX-License-Identifier: Apache-2.0
//! Equality-consistent `Hash`, `Ord`, `Default`, and conversion implementations
//! compiled out under `--cfg charon`.

use crate::hex::HexError;
use crate::status::{FaultClass, NonZeroStatusCode, RefusalCode, UCode, UStatus, UStatusCode};
use crate::time::{BootMs, DurationMs, EpochMs, MonoMs, TtlMs};
use crate::uuid::{UuidError, UUID};
use crate::wire::NoEnvelope;
use core::cmp::Ordering;
use core::hash::{Hash, Hasher};

macro_rules! impl_hash_ord_by {
    ($($ty:ty => $key:ident),+ $(,)?) => {
        $(
            impl Hash for $ty {
                #[inline]
                fn hash<H: Hasher>(&self, state: &mut H) {
                    self.$key().hash(state);
                }
            }

            impl Ord for $ty {
                #[inline]
                fn cmp(&self, other: &Self) -> Ordering {
                    self.$key().cmp(&other.$key())
                }
            }

            impl PartialOrd for $ty {
                #[inline]
                fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                    Some(self.cmp(other))
                }
            }
        )+
    };
}

macro_rules! impl_default_value {
    ($($ty:ty => $val:expr),+ $(,)?) => {
        $(
            impl Default for $ty {
                #[inline]
                fn default() -> Self {
                    $val
                }
            }
        )+
    };
}

impl_hash_ord_by!(
    FaultClass => as_u8,
    UCode => to_i32,
    UStatusCode => raw_code,
    NonZeroStatusCode => raw_code,
    RefusalCode => code,
);

impl_default_value!(
    UStatus<'_> => UStatus::success(),
    UStatusCode => UStatusCode::OK,
    NoEnvelope => NoEnvelope,
    EpochMs => EpochMs::ZERO,
    MonoMs => MonoMs::ZERO,
    BootMs => BootMs::ZERO,
    DurationMs => DurationMs::ZERO,
);

impl From<TtlMs> for DurationMs {
    #[inline]
    fn from(ttl: TtlMs) -> Self {
        DurationMs::from_ttl(ttl)
    }
}

impl Hash for HexError {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        core::mem::discriminant(self).hash(state);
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

#[cfg(test)]
mod tests {
    extern crate alloc;

    use super::*;
    use crate::attributes::{AuthoritySink, RpcPriority, UPriority};
    use crate::loan::{ReceiveFault, WriteFault};
    use crate::transport::ReturnRefused;
    use crate::uri::UUri;

    #[test]
    fn cold_defaults_ordering_and_conversions() {
        let make_no_envelope: fn() -> NoEnvelope = Default::default;
        assert_eq!(make_no_envelope(), NoEnvelope);
        assert!(UStatusCode::default().is_ok());
        assert_eq!(UStatusCode::default(), UStatusCode::OK);
        assert_eq!(UStatus::default(), UStatus::success());
        assert_eq!(EpochMs::default(), EpochMs::ZERO);
        assert_eq!(MonoMs::default(), MonoMs::ZERO);
        assert_eq!(BootMs::default(), BootMs::ZERO);
        assert!(DurationMs::default().is_zero());

        assert!(!UStatus::success().is_err());
        assert!(UStatus::from_code(UCode::Internal).is_err());

        assert!(FaultClass::Transient < FaultClass::Integrity);
        assert!(UCode::Ok < UCode::Internal);
        assert!(UStatusCode::from_raw(-1) < UStatusCode::OK);
        assert!(NonZeroStatusCode::CANCELLED < NonZeroStatusCode::INTERNAL);
        assert!(RefusalCode::CANCELLED < RefusalCode::INTERNAL);

        assert_eq!(
            RefusalCode::from(WriteFault::Slot(UStatusCode::ABORTED)),
            RefusalCode::ABORTED
        );
        assert_eq!(
            RefusalCode::from(ReceiveFault::Poll(UStatusCode::from_raw(99))),
            RefusalCode::INTERNAL
        );

        let return_refused = ReturnRefused::consumed(UStatusCode::ABORTED);
        assert_eq!(
            alloc::format!("{return_refused}"),
            "return refused: ABORTED"
        );
        assert_eq!(alloc::format!("{}", RpcPriority::CS5), "CS5");
        assert_eq!(UPriority::from(RpcPriority::CS5), UPriority::CS5);
        assert_eq!(DurationMs::from(TtlMs::MS_500).as_millis(), 500);
        assert_eq!(RpcPriority::try_from(UPriority::CS6), Ok(RpcPriority::CS6));
        assert!(RpcPriority::try_from(UPriority::CS3).is_err());

        let authority_uri =
            UUri::parse(b"//v/FFFF/FFFF/FF/FFFF").expect("valid authority sink URI");
        let sink = AuthoritySink::try_from(&authority_uri).expect("valid authority sink");
        assert_eq!(sink.as_ref(), &authority_uri);
    }
}
