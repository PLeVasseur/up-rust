// SPDX-License-Identifier: Apache-2.0
//! The owned, wire-neutral message.

use std::fmt;

use up_core::attributes::UAttributesValidationError;
use up_core::{UCode, UUID};

use crate::attributes::{UAttributes, UAttributesImportError};
use crate::status::UStatus;
use crate::wire::{WireDecoder, WireEncoder};
use crate::{ByteChunk, PayloadConversionError};

/// Prints a byte length in place of payload bytes.
pub(crate) struct Length(pub(crate) usize);

impl fmt::Debug for Length {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0)
    }
}

/// An owned, wire-neutral message: a valid header and an optional opaque payload.
///
/// An absent payload (`None`) and a present empty one (`Some(vec![])`) are different messages, and the
/// header says which one it is: it has an encoding exactly when there is a payload.
/// [`UMessage::from_parts`] and [`UMessage::encode`] enforce that, so every `UMessage` is valid.
/// `Debug` prints the payload's length and never its bytes.
///
/// ```
/// use up_rust::{EncodingId, UAttributes, UMessage};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let header = UAttributes::publish(up_rust::UUID::from_words(0x0190_e4c3_1a2b_7000,0x8000_0000_0000_0001), "/10AB/1/1/8001".parse()?)?;
/// let absent = UMessage::from_parts(header.clone(), None)?;
/// let empty = UMessage::from_parts(header.clone().with_encoding(EncodingId(1)), Some(vec![]))?;
/// assert_eq!((absent.try_payload()?, empty.try_payload()?), (None, Some(&[][..])));
/// // The header and the payload must agree.
/// assert!(UMessage::from_parts(header, Some(vec![])).is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, PartialEq, Eq)]
#[must_use]
pub struct UMessage {
    attributes: UAttributes,
    payload: Option<ByteChunk>,
}

impl UMessage {
    /// Publishes a present payload, including a present empty region.
    ///
    /// # Errors
    /// An invalid ID or topic.
    pub fn publish_with(
        id: UUID,
        topic: crate::UUri,
        encoding: crate::EncodingId,
        payload: impl Into<ByteChunk>,
    ) -> Result<Self, UAttributesValidationError> {
        Self::from_byte_chunk(
            UAttributes::publish(id, topic)?.with_encoding(encoding),
            Some(payload.into()),
        )
    }
    /// Borrows a checked payload without coalescing.
    ///
    /// # Errors
    /// An external buffer no longer has the expected extent.
    pub fn try_payload(&self) -> Result<Option<&[u8]>, UStatus> {
        self.payload
            .as_ref()
            .map(ByteChunk::try_as_slice)
            .transpose()
    }

    /// A message made of a header and a payload.
    ///
    /// # Errors
    ///
    /// The first rule that the header breaks, including the agreement of encoding and payload.
    pub fn from_parts(
        attributes: UAttributes,
        payload: Option<Vec<u8>>,
    ) -> Result<Self, UAttributesValidationError> {
        Self::from_byte_chunk(attributes, payload.map(ByteChunk::from))
    }

    /// Shares an immutable contiguous region directly with listeners and clones.
    ///
    /// # Errors
    ///
    /// The first validation error, including a payload presence mismatch.
    pub fn from_byte_chunk(
        attributes: UAttributes,
        payload: Option<ByteChunk>,
    ) -> Result<Self, UAttributesValidationError> {
        attributes.validate(payload.is_some())?;
        Ok(Self::from_valid_parts(attributes, payload))
    }

    /// Joins parts that were validated together.
    pub(crate) fn from_valid_parts(attributes: UAttributes, payload: Option<ByteChunk>) -> Self {
        UMessage {
            attributes,
            payload,
        }
    }

    /// A message whose payload is `value` encoded by `encoder`. Set the encoding of `attributes`
    /// first: the header is checked before the encoder runs.
    ///
    /// # Errors
    ///
    /// `INVALID_ARGUMENT` for a header that breaks a rule or has no encoding, otherwise the encoder's
    /// refusal, unchanged.
    pub fn encode<T: ?Sized>(
        attributes: UAttributes,
        value: &T,
        encoder: &(impl WireEncoder<T> + ?Sized),
    ) -> Result<Self, UStatus> {
        attributes.validate(true)?;
        let mut payload = Vec::new();
        encoder
            .encode(value, &mut payload)
            .map_err(UStatus::for_refusal)?;
        Ok(UMessage {
            attributes,
            payload: Some(payload.into()),
        })
    }

    /// The payload decoded by `decoder`. A present empty payload is decoded; an absent one is refused
    /// and the decoder does not run. Use [`UMessage::decode_optional`] when absence is expected.
    ///
    /// # Errors
    ///
    /// `INVALID_ARGUMENT` for an absent payload, otherwise the decoder's refusal, unchanged.
    pub fn decode<T>(&self, decoder: &(impl WireDecoder<T> + ?Sized)) -> Result<T, UStatus> {
        match self.try_payload()? {
            Some(bytes) => decoder.decode(bytes).map_err(UStatus::for_refusal),
            None => Err(UStatus::fail(
                UCode::InvalidArgument,
                "the message has no payload to decode",
            )),
        }
    }

    /// The payload decoded by `decoder`, or `None` for an absent payload, for which the decoder does
    /// not run.
    ///
    /// # Errors
    ///
    /// The decoder's refusal, unchanged.
    pub fn decode_optional<T>(
        &self,
        decoder: &(impl WireDecoder<T> + ?Sized),
    ) -> Result<Option<T>, UStatus> {
        self.try_payload()?
            .map(|bytes| decoder.decode(bytes).map_err(UStatus::for_refusal))
            .transpose()
    }

    /// The message ID.
    pub fn id(&self) -> UUID {
        self.attributes.id()
    }

    /// The header.
    #[must_use = "borrows the header"]
    pub fn attributes(&self) -> &UAttributes {
        &self.attributes
    }

    /// Borrows the immutable view for zero-copy sharing.
    #[must_use]
    pub fn payload_chunk(&self) -> Option<&ByteChunk> {
        self.payload.as_ref()
    }

    /// Moves out the header and a shared byte view, preserving the original owner.
    pub fn into_byte_parts(self) -> (UAttributes, Option<ByteChunk>) {
        (self.attributes, self.payload)
    }

    /// Borrows this message as a first-class [`up_core::UMessage`] for synchronous [`up_core::Tx`]
    /// backends.
    ///
    /// # Errors
    ///
    /// `FAILED_PRECONDITION` if an external payload owner drifted in extent.
    pub fn try_as_core_message(&self) -> Result<up_core::UMessage<'_>, UStatus> {
        let payload = self.try_payload()?;
        Ok(up_core::UMessage::new(
            self.attributes.as_attributes_ref(),
            payload,
        ))
    }

    /// Preserve absence, move an exclusive vector or copy a checked shared range.
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use up_rust::{EncodingId, OwnedFrame, UAttributes, UMessage, UUID};
    /// let id = UUID::from_words(0x0190_e4c3_1a2b_7000, 0x8000_0000_0000_0001);
    /// let header = UAttributes::publish(id, "/10AB/1/1/8001".parse()?)?;
    /// let message = UMessage::from_parts(header.with_encoding(EncodingId(1)), Some(vec![]))?;
    /// let received = OwnedFrame::from(message).try_into_message()?;
    /// assert_eq!(received.try_into_parts()?.1, Some(vec![]));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// A changed extent or failed allocation returns the message with its owner.
    pub fn try_into_parts(
        self,
    ) -> Result<(UAttributes, Option<Vec<u8>>), PayloadConversionError<Self>> {
        match self.payload.map(ByteChunk::try_into_vec).transpose() {
            Ok(bytes) => Ok((self.attributes, bytes)),
            Err(error) => {
                let (status, chunk) = error.into_parts();
                Err(PayloadConversionError::new(
                    status,
                    Self::from_valid_parts(self.attributes, Some(chunk)),
                ))
            }
        }
    }
}

impl TryFrom<&up_core::UMessage<'_>> for UMessage {
    type Error = UAttributesImportError;

    fn try_from(core: &up_core::UMessage<'_>) -> Result<Self, Self::Error> {
        let Some(header) = core.attributes() else {
            return Err(UAttributesImportError::Validation(
                UAttributesValidationError::MissingAttributes,
            ));
        };
        header.validate(core.payload().is_some())?;
        let attributes = UAttributes::try_from(header)?;
        let payload = core.payload().map(|bytes| ByteChunk::from(bytes.to_vec()));
        Ok(Self::from_valid_parts(attributes, payload))
    }
}

impl fmt::Debug for UMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UMessage")
            .field("attributes", &self.attributes)
            .field(
                "payload",
                &self.payload.as_ref().map(|bytes| Length(bytes.span())),
            )
            .finish()
    }
}
