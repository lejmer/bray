use crate::tag::WireTag;
use crate::{InterfaceValidationError, ValidatedInterfaceSection};

pub(super) fn validate_record_count(
    section: ValidatedInterfaceSection<'_>,
    counts: impl IntoIterator<Item = usize>,
) -> Result<(), InterfaceValidationError> {
    let mut total = 0_u64;

    for count in counts {
        // Every supported host has at most 64-bit sizes.
        let count = count as u64;

        total = total.checked_add(count).ok_or(crate::semantic::codec::malformed(
            crate::InterfaceMalformedCause::NumericOverflow {
                field: crate::InterfaceValidationField::RecordCount,
                value: count,
                target: crate::InterfaceIntegerTarget::U64,
            },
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

pub(super) fn decode_tag<T: WireTag>(
    field: crate::InterfaceValidationField,
    value: u32,
) -> Result<T, InterfaceValidationError> {
    T::from_wire(value).ok_or(crate::semantic::codec::invalid_discriminant(field, value))
}
