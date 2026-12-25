use std::sync::Arc;

use crate::{
    InterfaceCompressionFailure, InterfaceIntegerTarget, InterfaceMalformedCause, InterfaceValidationContext,
    InterfaceValidationError, InterfaceValidationField,
};

const COMPRESSION_LEVEL: i32 = 3;
const MAXIMUM_WINDOW_LOG: u32 = 20;
const MINIMUM_COMPRESSION_INPUT: usize = 1024;
const MINIMUM_COMPRESSION_SAVING: usize = 64;

/// Exact encoding of one package implementation payload.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub(crate) enum ImplementationPayloadEncoding {
    /// Revision-one uncompressed canonical payload bytes.
    Raw = 0,
    /// Revision-one deterministic Zstandard frame.
    ZstdFrame = 1,
}

impl ImplementationPayloadEncoding {
    pub(crate) const fn from_wire_value(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Raw),
            1 => Some(Self::ZstdFrame),
            _ => None,
        }
    }

    /// Returns the stable revisioned wire identifier.
    pub(crate) const fn wire_value(self) -> u8 {
        self as u8
    }
}

pub(crate) fn encode_payload(
    context: InterfaceValidationContext,
    decoded: &[u8],
) -> Result<(ImplementationPayloadEncoding, Vec<u8>), InterfaceValidationError> {
    if decoded.len() < MINIMUM_COMPRESSION_INPUT {
        return Ok((ImplementationPayloadEncoding::Raw, decoded.to_vec()));
    }

    let mut compressor = zstd::bulk::Compressor::new(COMPRESSION_LEVEL)
        .expect("the zstd encoder initializes at the fixed compression level");

    compressor
        .include_checksum(true)
        .and_then(|_| compressor.include_contentsize(true))
        .and_then(|_| compressor.include_dictid(false))
        .and_then(|_| compressor.long_distance_matching(false))
        .and_then(|_| compressor.window_log(MAXIMUM_WINDOW_LOG))
        .expect("the zstd encoder accepts the fixed deterministic settings");

    let mut compressed = Vec::with_capacity(zstd::zstd_safe::compress_bound(decoded.len()));

    compressor.context_mut().compress2(&mut compressed, decoded).map_err(|code| {
        InterfaceValidationError::Compression {
            context,
            cause: InterfaceCompressionFailure::Encoding { code: code as u64 },
        }
    })?;

    if compressed
        .len()
        .checked_add(MINIMUM_COMPRESSION_SAVING)
        .is_some_and(|minimum_raw_length| minimum_raw_length <= decoded.len())
    {
        return Ok((ImplementationPayloadEncoding::ZstdFrame, compressed));
    }

    Ok((ImplementationPayloadEncoding::Raw, decoded.to_vec()))
}

pub(crate) fn decode_zstd_frame(
    context: InterfaceValidationContext,
    encoded: &[u8],
    decoded_length: u64,
) -> Result<Arc<[u8]>, InterfaceValidationError> {
    let capacity = usize::try_from(decoded_length).map_err(|_| InterfaceValidationError::Malformed {
        context,
        cause: InterfaceMalformedCause::NumericOverflow {
            field: InterfaceValidationField::DecodedLength,
            value: decoded_length,
            target: InterfaceIntegerTarget::Usize,
        },
    })?;

    let mut decompressor = zstd::zstd_safe::DCtx::create();

    decompressor
        .set_parameter(zstd::zstd_safe::DParameter::WindowLogMax(MAXIMUM_WINDOW_LOG))
        .expect("the zstd decoder accepts the fixed window limit");

    let mut decoded = Vec::with_capacity(capacity);

    decompressor
        .decompress(&mut decoded, encoded)
        .map_err(|code| InterfaceValidationError::Compression {
            context,
            cause: InterfaceCompressionFailure::Decoding { code: code as u64 },
        })?;

    if decoded.len() != capacity {
        return Err(InterfaceValidationError::Compression {
            context,
            cause: InterfaceCompressionFailure::DecodedLengthMismatch {
                expected: decoded_length,
                actual: decoded.len() as u64,
            },
        });
    }

    Ok(decoded.into())
}

#[cfg(test)]
mod tests {
    use super::{ImplementationPayloadEncoding, decode_zstd_frame, encode_payload};
    use crate::InterfaceValidationContext;

    #[test]
    fn canonical_policy_compresses_only_when_the_fixed_saving_is_met() {
        let small = vec![0; 1023];
        let compressible = vec![0; 4096];

        assert_eq!(
            encode_payload(InterfaceValidationContext::Artifact, &small).map(|(encoding, _)| encoding),
            Ok(ImplementationPayloadEncoding::Raw)
        );

        let (encoding, encoded) = encode_payload(InterfaceValidationContext::Artifact, &compressible)
            .unwrap_or_else(|error| panic!("compressible payload must encode: {error:?}"));

        assert_eq!(encoding, ImplementationPayloadEncoding::ZstdFrame);

        let decoded = decode_zstd_frame(InterfaceValidationContext::Artifact, &encoded, 4096)
            .unwrap_or_else(|error| panic!("canonical frame must decode: {error:?}"));

        assert_eq!(decoded.as_ref(), compressible);
    }

    #[test]
    fn decoding_failures_carry_the_zstd_error_code() {
        let (_, mut encoded) = encode_payload(InterfaceValidationContext::Artifact, &[0x5a; 4096])
            .unwrap_or_else(|error| panic!("compressible payload must encode: {error:?}"));

        let checksum = encoded.last_mut().expect("a zstd frame ends with its checksum");

        *checksum ^= 0xff;

        let Err(crate::InterfaceValidationError::Compression {
            cause: crate::InterfaceCompressionFailure::Decoding { code },
            ..
        }) = decode_zstd_frame(InterfaceValidationContext::Artifact, &encoded, 4096)
        else {
            panic!("a frame with a wrong checksum must fail to decode");
        };

        let code = usize::try_from(code).expect("zstd error codes fit in usize");

        assert_eq!(zstd::zstd_safe::get_error_name(code), "Restored data doesn't match checksum");
    }

    #[test]
    fn canonical_compression_is_byte_deterministic() {
        let decoded = vec![0x5a; 4096];
        let first = encode_payload(InterfaceValidationContext::Artifact, &decoded);
        let second = encode_payload(InterfaceValidationContext::Artifact, &decoded);

        assert_eq!(first, second);
    }
}
