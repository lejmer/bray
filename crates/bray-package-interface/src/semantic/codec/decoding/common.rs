use crate::semantic::codec::common::read_u32;
use crate::tag::WireTag;
use crate::wire::WireReader;
use crate::{InterfaceValidationError, ValidatedInterfaceSection};

pub(super) fn validate_record_count(
    section: ValidatedInterfaceSection<'_>,
    counts: impl IntoIterator<Item = usize>,
) -> Result<(), InterfaceValidationError> {
    let mut total = 0_u64;

    for count in counts {
        total = total
            .checked_add(u64::try_from(count).map_err(|_| {
                crate::semantic::codec::invalid_value(crate::InterfaceValidationField::RecordCount)
            })?)
            .ok_or(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::RecordCount,
            ))?;
    }

    if total != section.record_count() {
        return Err(InterfaceValidationError::Malformed {
            context: crate::InterfaceValidationContext::Section(section.tag()),
            cause: crate::InterfaceMalformedCause::CountMismatch {
                field: crate::InterfaceValidationField::RecordCount,
                expected: section.record_count(),
                actual: total,
            },
        });
    }

    Ok(())
}

pub(super) fn decode_tag<T: WireTag>(value: u32) -> Result<T, InterfaceValidationError> {
    T::from_wire(value).ok_or(crate::semantic::codec::invalid_discriminant(
        crate::InterfaceValidationField::Discriminant,
        value,
    ))
}

pub(in crate::semantic::codec) fn decode_bool(
    reader: &mut WireReader<'_>,
    field: crate::InterfaceValidationField,
) -> Result<bool, InterfaceValidationError> {
    match read_u32(reader)? {
        0 => Ok(false),
        1 => Ok(true),
        raw => Err(crate::semantic::codec::invalid_discriminant(field, raw)),
    }
}
