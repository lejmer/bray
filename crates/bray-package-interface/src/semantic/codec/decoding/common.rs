use crate::tag::WireTag;
use crate::{InterfaceValidationError, ValidatedInterfaceSection};

pub(super) fn validate_record_count(
    section: ValidatedInterfaceSection<'_>,
    counts: impl IntoIterator<Item = usize>,
) -> Result<(), InterfaceValidationError> {
    // Each table count was read as a u32, and a section holds only a few tables, so the sum fits a u64.
    let total = counts.into_iter().map(|count| count as u64).sum::<u64>();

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
