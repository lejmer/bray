use std::sync::Arc;

use bray_symbols::InterfaceSymbolId;

use crate::decode::wire_error;
use crate::wire::WireReader;
use crate::{
    InterfaceIntegerTarget, InterfaceLimit, InterfaceMalformedCause, InterfaceValidationContext,
    InterfaceValidationError, InterfaceValidationField, InterfaceValidationLimits,
};

use crate::implementation::hash::{compute_payload_content_hash, compute_payload_hash};

use super::{ImplementationDirectoryEntry, ImplementationPayloadKind};

pub(super) fn decode_directory_entry(
    reader: &mut WireReader<'_>,
    directory_offset: usize,
    expected_offset: usize,
    index: u64,
    limits: InterfaceValidationLimits,
) -> Result<ImplementationDirectoryEntry, InterfaceValidationError> {
    let provisional_context = InterfaceValidationContext::ImplementationEntry { index, raw_kind: 0 };

    let owner = InterfaceSymbolId::new(
        reader
            .read_u32()
            .map_err(wire_error(provisional_context, InterfaceValidationField::Owner))?,
    );

    let raw_kind = reader
        .read_u8()
        .map_err(wire_error(provisional_context, InterfaceValidationField::EntryKind))?;

    let context = InterfaceValidationContext::ImplementationEntry { index, raw_kind };

    let raw_compatibility = reader
        .read_u8()
        .map_err(wire_error(context, InterfaceValidationField::SectionCompatibility))?;

    let compatibility = crate::InterfaceSectionCompatibility::from_wire_value(raw_compatibility).ok_or_else(|| {
        InterfaceValidationError::Malformed {
            context,
            cause: InterfaceMalformedCause::InvalidDiscriminant {
                field: InterfaceValidationField::SectionCompatibility,
                actual: u64::from(raw_compatibility),
            },
        }
    })?;

    let raw_encoding = reader
        .read_u8()
        .map_err(wire_error(context, InterfaceValidationField::EntryEncoding))?;

    let reserved = reader
        .read_u8()
        .map_err(wire_error(context, InterfaceValidationField::ReservedBytes))?;

    if reserved != 0 {
        return Err(value_mismatch(
            context,
            InterfaceValidationField::ReservedBytes,
            0,
            u64::from(reserved),
        ));
    }

    let section_revision = crate::InterfaceSectionRevision::new(
        reader
            .read_u16()
            .map_err(wire_error(context, InterfaceValidationField::SectionRevision))?,
    );

    let reserved = reader
        .read_u16()
        .map_err(wire_error(context, InterfaceValidationField::ReservedBytes))?;

    if reserved != 0 {
        return Err(value_mismatch(
            context,
            InterfaceValidationField::ReservedBytes,
            0,
            u64::from(reserved),
        ));
    }

    let discriminator = reader
        .read_array::<32>()
        .map_err(wire_error(context, InterfaceValidationField::PayloadDiscriminator))?;

    let family_size = reader
        .read_u32()
        .map_err(wire_error(context, InterfaceValidationField::RecordCount))?;

    let platform_service = match reader
        .read_u32()
        .map_err(wire_error(context, InterfaceValidationField::PlatformService))?
    {
        0 => None,
        id => Some(bray_runtime_interface::PlatformServiceRole::from_id(id).ok_or_else(|| {
            InterfaceValidationError::Malformed {
                context,
                cause: InterfaceMalformedCause::InvalidDiscriminant {
                    field: InterfaceValidationField::PlatformService,
                    actual: u64::from(id),
                },
            }
        })?),
    };

    let offset = reader
        .read_u64()
        .map_err(wire_error(context, InterfaceValidationField::EntryOffset))?;

    let encoded_length = reader
        .read_u64()
        .map_err(wire_error(context, InterfaceValidationField::EncodedLength))?;

    let decoded_length = reader
        .read_u64()
        .map_err(wire_error(context, InterfaceValidationField::DecodedLength))?;

    let record_count = reader
        .read_u64()
        .map_err(wire_error(context, InterfaceValidationField::RecordCount))?;

    let checksum = reader
        .read_array::<32>()
        .map_err(wire_error(context, InterfaceValidationField::Hash))?;

    let content_hash = reader
        .read_array::<32>()
        .map_err(wire_error(context, InterfaceValidationField::ContentHash))?;

    let (payload_limits, payload_limit) = match ImplementationPayloadKind::from_raw(raw_kind) {
        Some(ImplementationPayloadKind::NativeIndex) => (
            limits.with_decoded_allocation(
                limits
                    .maximum(InterfaceLimit::DecodedAllocation)
                    .min(bray_native_artifact::NativeArtifactIndex::MAXIMUM_BYTES as u64),
            ),
            InterfaceLimit::DecodedAllocation,
        ),
        Some(ImplementationPayloadKind::NativeUnit) => (limits, InterfaceLimit::DecodedAllocation),
        _ => (limits, InterfaceLimit::BlobLength),
    };

    payload_limits.check(payload_limit, encoded_length)?;
    payload_limits.check(payload_limit, decoded_length)?;

    limits.check(InterfaceLimit::RecordCount, record_count)?;

    let offset = usize::try_from(offset)
        .map_err(|_| numeric_overflow(context, InterfaceValidationField::EntryOffset, offset))?;

    let encoded_length = usize::try_from(encoded_length)
        .map_err(|_| numeric_overflow(context, InterfaceValidationField::EncodedLength, encoded_length))?;

    let end = offset.checked_add(encoded_length).ok_or(InterfaceValidationError::Malformed {
        context,
        cause: InterfaceMalformedCause::RangeOverflow {
            offset: offset as u64,
            length: encoded_length as u64,
        },
    })?;

    if offset != expected_offset {
        return Err(InterfaceValidationError::Malformed {
            context,
            cause: InterfaceMalformedCause::OrderingViolation {
                field: InterfaceValidationField::EntryOffset,
                previous: expected_offset as u64,
                actual: offset as u64,
            },
        });
    }

    if end > directory_offset {
        return Err(InterfaceValidationError::Truncated {
            context,
            field: InterfaceValidationField::RecordPayload,
            offset: offset as u64,
            expected_length: encoded_length as u64,
            actual_length: directory_offset.saturating_sub(offset) as u64,
        });
    }

    let kind = ImplementationPayloadKind::from_raw(raw_kind);

    if kind.is_some() {
        if compatibility != crate::InterfaceSectionCompatibility::Required {
            return Err(value_mismatch(
                context,
                InterfaceValidationField::SectionCompatibility,
                u64::from(crate::InterfaceSectionCompatibility::Required.wire_value()),
                u64::from(compatibility.wire_value()),
            ));
        }

        if section_revision != crate::InterfaceSectionRevision::CURRENT {
            return Err(value_mismatch(
                context,
                InterfaceValidationField::SectionRevision,
                u64::from(crate::InterfaceSectionRevision::CURRENT.raw()),
                u64::from(section_revision.raw()),
            ));
        }

        if record_count != 1 {
            return Err(value_mismatch(context, InterfaceValidationField::RecordCount, 1, record_count));
        }
    } else if compatibility == crate::InterfaceSectionCompatibility::Required {
        // A reader may skip an unknown payload kind only when the entry says it may.
        return Err(InterfaceValidationError::Malformed {
            context,
            cause: InterfaceMalformedCause::InvalidDiscriminant {
                field: InterfaceValidationField::EntryKind,
                actual: u64::from(raw_kind),
            },
        });
    }

    validate_payload_address(context, kind, owner, discriminator, family_size, platform_service, limits)?;

    let encoding = crate::InterfaceSectionEncoding::from_wire_value(raw_encoding).ok_or_else(|| {
        invalid_discriminant(context, InterfaceValidationField::EntryEncoding, u64::from(raw_encoding))
    })?;

    if encoding == crate::InterfaceSectionEncoding::Raw
        && encoded_length != usize::try_from(decoded_length).unwrap_or(usize::MAX)
    {
        return Err(InterfaceValidationError::Malformed {
            context,
            cause: InterfaceMalformedCause::LengthMismatch {
                field: InterfaceValidationField::DecodedLength,
                expected: decoded_length,
                actual: encoded_length as u64,
            },
        });
    }

    let entry = ImplementationDirectoryEntry {
        index,
        owner,
        raw_kind,
        kind,
        compatibility,
        encoding,
        discriminator,
        family_size,
        platform_service,
        decoded_length,
        record_count,
        checksum,
        content_hash,
        payload: offset..end,
    };

    Ok(entry)
}

pub(super) fn decode_entry_payload(
    encoded: Arc<[u8]>,
    entry: &ImplementationDirectoryEntry,
    limits: InterfaceValidationLimits,
) -> Result<Arc<[u8]>, InterfaceValidationError> {
    let context = InterfaceValidationContext::ImplementationEntry { index: entry.index, raw_kind: entry.raw_kind };

    limits.check(InterfaceLimit::DecodedAllocation, entry.decoded_length)?;

    let actual_checksum = compute_payload_hash(entry, &encoded);

    if actual_checksum != entry.checksum {
        return Err(InterfaceValidationError::PayloadChecksumMismatch {
            context,
            expected: entry.checksum,
            actual: actual_checksum,
        });
    }

    let decoded = match entry.encoding {
        crate::InterfaceSectionEncoding::Raw => encoded,
        crate::InterfaceSectionEncoding::ZstdFrame => {
            crate::encoding::decode_zstd_frame(context, &encoded, entry.decoded_length)?
        }
    };

    let content_hash = compute_payload_content_hash(entry.owner, entry.raw_kind, entry.discriminator, &decoded);

    if content_hash != entry.content_hash {
        return Err(InterfaceValidationError::PayloadContentHashMismatch {
            context,
            expected: entry.content_hash,
            actual: content_hash,
        });
    }

    if entry.kind == Some(ImplementationPayloadKind::NativeUnit) {
        let actual =
            bray_base::sha256_reader(decoded.as_ref()).expect("reading in-memory native unit bytes cannot fail");

        if actual != entry.discriminator {
            return Err(InterfaceValidationError::NativeUnitDigestMismatch { expected: entry.discriminator, actual });
        }
    }

    Ok(decoded)
}

const fn invalid_discriminant(
    context: InterfaceValidationContext,
    field: InterfaceValidationField,
    actual: u64,
) -> InterfaceValidationError {
    InterfaceValidationError::Malformed {
        context,
        cause: InterfaceMalformedCause::InvalidDiscriminant { field, actual },
    }
}

const fn value_mismatch(
    context: InterfaceValidationContext,
    field: InterfaceValidationField,
    expected: u64,
    actual: u64,
) -> InterfaceValidationError {
    InterfaceValidationError::Malformed {
        context,
        cause: InterfaceMalformedCause::ValueMismatch { field, expected, actual },
    }
}

const fn numeric_overflow(
    context: InterfaceValidationContext,
    field: InterfaceValidationField,
    value: u64,
) -> InterfaceValidationError {
    InterfaceValidationError::Malformed {
        context,
        cause: InterfaceMalformedCause::NumericOverflow {
            field,
            value,
            target: InterfaceIntegerTarget::Usize,
        },
    }
}

/// Checks the address fields that each implementation payload kind fixes, one field at a time.
fn validate_payload_address(
    context: InterfaceValidationContext,
    kind: Option<ImplementationPayloadKind>,
    owner: InterfaceSymbolId,
    discriminator: [u8; 32],
    family_size: u32,
    platform_service: Option<bray_runtime_interface::PlatformServiceRole>,
    limits: InterfaceValidationLimits,
) -> Result<(), InterfaceValidationError> {
    let owner_is_zero = || {
        if owner.raw() == 0 {
            Ok(())
        } else {
            Err(value_mismatch(
                context,
                InterfaceValidationField::Owner,
                0,
                u64::from(owner.raw()),
            ))
        }
    };

    // The bytes past the part a payload kind uses are padding and must be zero.
    let discriminator_is_zero_from = |start: usize| match discriminator[start..].iter().position(|byte| *byte != 0) {
        None => Ok(()),
        Some(offset) => Err(InterfaceValidationError::Malformed {
            context,
            cause: InterfaceMalformedCause::InvalidValueAt {
                field: InterfaceValidationField::PayloadDiscriminatorPadding,
                index: (start + offset) as u64,
            },
        }),
    };

    let family_size_is_zero = || {
        if family_size == 0 {
            Ok(())
        } else {
            Err(value_mismatch(
                context,
                InterfaceValidationField::FamilySize,
                0,
                u64::from(family_size),
            ))
        }
    };

    let no_platform_service = || match platform_service {
        None => Ok(()),
        Some(_) => Err(InterfaceValidationError::Malformed {
            context,
            cause: InterfaceMalformedCause::Unsupported { field: InterfaceValidationField::PlatformService },
        }),
    };

    match kind {
        Some(ImplementationPayloadKind::ExecutableTemplate) => {
            limits.check(InterfaceLimit::RecordCount, u64::from(family_size))?;

            if family_size == 0 {
                return Err(InterfaceValidationError::Malformed {
                    context,
                    cause: InterfaceMalformedCause::InvalidSemanticValue {
                        field: InterfaceValidationField::FamilySize,
                        defect: bray_diagnostics::DiagnosticSemanticValueDefect::NonZeroIntegerZero,
                    },
                });
            }

            let slot = u32::from_le_bytes([
                discriminator[0],
                discriminator[1],
                discriminator[2],
                discriminator[3],
            ]);

            if slot >= family_size {
                return Err(InterfaceValidationError::Malformed {
                    context,
                    cause: InterfaceMalformedCause::InvalidReference {
                        field: InterfaceValidationField::PayloadDiscriminator,
                        index: u64::from(slot),
                        available: u64::from(family_size),
                    },
                });
            }

            discriminator_is_zero_from(4)?;
        }
        Some(ImplementationPayloadKind::Identity) => {
            owner_is_zero()?;
            discriminator_is_zero_from(0)?;
            family_size_is_zero()?;
            no_platform_service()?;
        }
        Some(ImplementationPayloadKind::NativeIndex) => {
            owner_is_zero()?;

            if !matches!(discriminator[0], 0..=2) {
                return Err(invalid_discriminant(
                    context,
                    InterfaceValidationField::PayloadDiscriminator,
                    u64::from(discriminator[0]),
                ));
            }

            discriminator_is_zero_from(1)?;
            family_size_is_zero()?;
            no_platform_service()?;
        }
        Some(ImplementationPayloadKind::ConstantCallableBody | ImplementationPayloadKind::NativeBoundary) => {
            discriminator_is_zero_from(0)?;
            family_size_is_zero()?;
            no_platform_service()?;
        }
        Some(ImplementationPayloadKind::PreSpecializedMir | ImplementationPayloadKind::NativeUnit) => {
            owner_is_zero()?;
            family_size_is_zero()?;
            no_platform_service()?;
        }
        Some(ImplementationPayloadKind::NativeBinding) => {
            if owner.raw() == 0 {
                return Err(InterfaceValidationError::Malformed {
                    context,
                    cause: InterfaceMalformedCause::Missing { field: InterfaceValidationField::Owner },
                });
            }

            family_size_is_zero()?;
            no_platform_service()?;
        }
        None => {}
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use bray_runtime_interface::PlatformServiceRole;
    use bray_symbols::InterfaceSymbolId;

    use super::validate_payload_address;
    use crate::implementation::artifact::ImplementationPayloadKind as Kind;
    use crate::{
        InterfaceMalformedCause as Cause, InterfaceValidationContext, InterfaceValidationError,
        InterfaceValidationField as Field, InterfaceValidationLimits,
    };

    #[test]
    fn payload_addresses_name_the_field_that_breaks_their_kind() {
        let template_slot = |slot: u8| {
            let mut discriminator = [0; 32];

            discriminator[0] = slot;

            discriminator
        };

        let mut padded = [0; 32];

        padded[5] = 1;

        let cases = [
            (
                Kind::Identity,
                1,
                [0; 32],
                0,
                None,
                Cause::ValueMismatch { field: Field::Owner, expected: 0, actual: 1 },
            ),
            (
                Kind::Identity,
                0,
                padded,
                0,
                None,
                Cause::InvalidValueAt {
                    field: Field::PayloadDiscriminatorPadding,
                    index: 5,
                },
            ),
            (
                Kind::Identity,
                0,
                [0; 32],
                2,
                None,
                Cause::ValueMismatch { field: Field::FamilySize, expected: 0, actual: 2 },
            ),
            (
                Kind::Identity,
                0,
                [0; 32],
                0,
                Some(PlatformServiceRole::StandardOutputFlush),
                Cause::Unsupported { field: Field::PlatformService },
            ),
            (
                Kind::ExecutableTemplate,
                0,
                [0; 32],
                0,
                None,
                Cause::InvalidSemanticValue {
                    field: Field::FamilySize,
                    defect: bray_diagnostics::DiagnosticSemanticValueDefect::NonZeroIntegerZero,
                },
            ),
            (
                Kind::ExecutableTemplate,
                0,
                template_slot(3),
                2,
                None,
                Cause::InvalidReference {
                    field: Field::PayloadDiscriminator,
                    index: 3,
                    available: 2,
                },
            ),
            (
                Kind::NativeIndex,
                0,
                template_slot(3),
                0,
                None,
                Cause::InvalidDiscriminant { field: Field::PayloadDiscriminator, actual: 3 },
            ),
            (Kind::NativeBinding, 0, [0; 32], 0, None, Cause::Missing { field: Field::Owner }),
        ];

        for (kind, owner, discriminator, family_size, platform_service, cause) in cases {
            assert_eq!(
                validate_payload_address(
                    InterfaceValidationContext::Artifact,
                    Some(kind),
                    InterfaceSymbolId::new(owner),
                    discriminator,
                    family_size,
                    platform_service,
                    InterfaceValidationLimits::default(),
                ),
                Err(InterfaceValidationError::Malformed {
                    context: InterfaceValidationContext::Artifact,
                    cause
                }),
                "{kind:?}"
            );
        }
    }
}
