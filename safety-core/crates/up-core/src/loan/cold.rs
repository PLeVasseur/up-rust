// SPDX-License-Identifier: Apache-2.0
//! Cold formatting, default, conversion, and error traits for `up_core::loan`.
//!
//! Non-custodial faults (`WriteFault`, `ReceiveFault`) implement `core::error::Error`.
//! Live custody carriers (`PublishFailure`, `ReceiveFailure`, `TransformFailure`)
//! intentionally do NOT implement `core::error::Error`.

use super::cursor::WireWriter;
use super::readers::{
    EnvelopedInPlaceReader, EnvelopedNativeReader, VerifiedReader, WireInPlaceReader,
};
use super::transform::{EnvelopedTransform, TransformOutcome};
use super::writers::{EnvelopedNativeWriter, EnvelopedWriter};
use super::{
    refusal_status, AcquiredOutcome, PublishFailure, ReceiveFailure, ReceiveFault, ReceiveOutcome,
    SlotCursor, TransformFailure, WriteFault,
};
use crate::status::{NonZeroStatusCode, RefusalCode, UStatusCode};
use crate::wire::{UNativeWire, USerializedWireCore, WireEnvelope, WireEnvelopeVerify};
use core::fmt;

impl<W: USerializedWireCore> fmt::Debug for WireWriter<'_, W> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WireWriter").finish_non_exhaustive()
    }
}

impl<W: USerializedWireCore> fmt::Debug for WireInPlaceReader<'_, W> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WireInPlaceReader").finish_non_exhaustive()
    }
}

impl<E: WireEnvelope, W: USerializedWireCore> fmt::Debug for EnvelopedWriter<'_, E, W> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvelopedWriter").finish_non_exhaustive()
    }
}

impl<E: WireEnvelope, W: UNativeWire> fmt::Debug for EnvelopedNativeWriter<'_, E, W> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvelopedNativeWriter")
            .finish_non_exhaustive()
    }
}

impl<V: WireEnvelopeVerify, R> fmt::Debug for VerifiedReader<'_, V, R> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedReader")
            .field("last_verified", &self.last_verified)
            .finish_non_exhaustive()
    }
}

impl<V: WireEnvelopeVerify, W: UNativeWire> fmt::Debug for EnvelopedNativeReader<'_, V, W> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvelopedNativeReader")
            .field("last_verified", &self.last_verified)
            .finish_non_exhaustive()
    }
}

impl<V: WireEnvelopeVerify, W: USerializedWireCore> fmt::Debug
    for EnvelopedInPlaceReader<'_, V, W>
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvelopedInPlaceReader")
            .field("last_verified", &self.last_verified)
            .finish_non_exhaustive()
    }
}

impl<V, E> fmt::Debug for EnvelopedTransform<'_, V, E> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvelopedTransform")
            .field("last_verified", &self.last_verified)
            .finish_non_exhaustive()
    }
}

impl Default for SlotCursor {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

macro_rules! impl_fault_status_conversions {
    ($($fault:ty),+ $(,)?) => {
        $(
            impl From<$fault> for RefusalCode {
                #[inline]
                fn from(fault: $fault) -> Self {
                    let refusal = fault.status().refusal_code();
                    refusal.unwrap_or(RefusalCode::INTERNAL)
                }
            }

            impl From<$fault> for NonZeroStatusCode {
                #[inline]
                fn from(fault: $fault) -> Self {
                    fault.nonzero_status()
                }
            }

            impl From<$fault> for UStatusCode {
                #[inline]
                fn from(fault: $fault) -> Self {
                    fault.to_status_code()
                }
            }
        )+
    };
}

impl_fault_status_conversions!(WriteFault, ReceiveFault);

impl fmt::Display for WriteFault {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Slot(code) => write!(f, "slot access failed: {}", refusal_status(*code)),
            Self::Writer(code) => write!(f, "writer failed: {}", refusal_status(*code)),
            Self::Overclaim { claimed, capacity } => {
                write!(
                    f,
                    "writer claimed more bytes than reserved ({claimed}/{capacity})"
                )
            }
        }
    }
}

impl core::error::Error for WriteFault {}

impl fmt::Display for PublishFailure {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reserve(code) => write!(f, "reserve failed: {}", refusal_status(*code)),
            Self::Write {
                fault,
                abort_refused: None,
            } => write!(f, "write aborted: {fault}"),
            Self::Write {
                fault,
                abort_refused: Some(debt),
            } => write!(f, "write failed ({fault}) and abort refused: {debt}"),
            Self::Commit(debt) => write!(f, "{debt}"),
        }
    }
}

impl fmt::Display for ReceiveFault {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Poll(code) => write!(f, "poll failed: {}", refusal_status(*code)),
            Self::Access(code) => write!(f, "loan access failed: {}", refusal_status(*code)),
            Self::Reader(code) => write!(f, "reader failed: {}", refusal_status(*code)),
        }
    }
}

impl core::error::Error for ReceiveFault {}

impl fmt::Display for ReceiveOutcome {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Frame => f.write_str("frame read and returned"),
            Self::Empty => f.write_str("queue empty"),
            Self::WorkLimit => f.write_str("work limit reached"),
            Self::Failed(fault) => write!(f, "{fault}"),
        }
    }
}

impl fmt::Display for AcquiredOutcome {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Frame => f.write_str("frame observed"),
            Self::AccessFailed(code) => {
                write!(f, "loan access failed: {}", refusal_status(*code))
            }
            Self::ReaderFailed(code) => write!(f, "reader failed: {}", refusal_status(*code)),
        }
    }
}

impl fmt::Display for ReceiveFailure {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "return refused ({}) after {}",
            self.return_refused.status(),
            self.outcome
        )
    }
}

impl fmt::Display for TransformOutcome {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transformed(written) => write!(f, "transformed {written} bytes"),
            Self::Empty => f.write_str("queue empty"),
            Self::WorkLimit => f.write_str("work limit reached"),
        }
    }
}

impl fmt::Display for TransformFailure {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("transform failed")?;
        if let Some(code) = self.cause {
            write!(f, " (cause: {})", refusal_status(code))?;
        }
        if let Some(debt) = &self.tx_refused {
            write!(f, " (tx: {debt})")?;
        }
        if let Some(debt) = &self.rx_refused {
            write!(f, " (rx: {})", debt.status())?;
        }
        Ok(())
    }
}
