use crate::wire::{WireDecodeError, WireEncoder, WireReader};
use crate::{
    ExecutableTemplateField, InterfaceLimit, InterfaceMalformedCause, InterfaceValidationContext,
    InterfaceValidationError, InterfaceValidationField, InterfaceValidationLimits,
};

pub(super) const FORMAT_VERSION: u32 = 1;

pub(super) fn write_bool(encoder: &mut WireEncoder, value: bool) {
    encoder.write_u32(u32::from(value));
}

pub(super) fn read_bool(
    reader: &mut WireReader<'_>,
    field: ExecutableTemplateField,
) -> Result<bool, InterfaceValidationError> {
    match read_u32(reader, field)? {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(unknown_tag(field, other)),
    }
}

pub(super) fn write_optional<T>(encoder: &mut WireEncoder, value: Option<T>, write: impl FnOnce(&mut WireEncoder, T)) {
    match value {
        Some(value) => {
            encoder.write_u32(1);
            write(encoder, value);
        }
        None => encoder.write_u32(0),
    }
}

pub(super) fn read_optional<T>(
    reader: &mut WireReader<'_>,
    field: ExecutableTemplateField,
    read: impl FnOnce(&mut WireReader<'_>) -> Result<T, InterfaceValidationError>,
) -> Result<Option<T>, InterfaceValidationError> {
    match read_u32(reader, field)? {
        0 => Ok(None),
        1 => read(reader).map(Some),
        other => Err(unknown_tag(field, other)),
    }
}

pub(super) fn write_count(encoder: &mut WireEncoder, count: usize) {
    encoder.write_count(count);
}

pub(super) fn read_count(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    field: impl Into<InterfaceValidationField>,
) -> Result<usize, InterfaceValidationError> {
    let count = read_u32(reader, field)?;

    limits.check(InterfaceLimit::TemplateGraphSize, u64::from(count))?;

    Ok(slot_index(count))
}

pub(super) fn read_u32(
    reader: &mut WireReader<'_>,
    field: impl Into<InterfaceValidationField>,
) -> Result<u32, InterfaceValidationError> {
    let field = field.into();

    reader.read_u32().map_err(|error| wire_error(field, error))
}

/// Maps a byte-reader failure to its exact position within the executable template payload.
pub(super) const fn wire_error(field: InterfaceValidationField, error: WireDecodeError) -> InterfaceValidationError {
    crate::decode::map_wire_error(InterfaceValidationContext::ExecutableTemplate, field, error)
}

/// Reports one structural failure of an executable template payload.
pub(super) fn malformed<E: From<InterfaceValidationError>>(cause: InterfaceMalformedCause) -> E {
    E::from(InterfaceValidationError::Malformed {
        context: InterfaceValidationContext::ExecutableTemplate,
        cause,
    })
}

/// Reports a closed wire tag that names no known value of `field`.
pub(super) fn unknown_tag<E: From<InterfaceValidationError>>(field: ExecutableTemplateField, raw: u32) -> E {
    malformed(InterfaceMalformedCause::InvalidDiscriminant { field: field.into(), actual: u64::from(raw) })
}

/// Reports a rule that a decoded executable template payload breaks.
pub(super) fn broken_rule<E: From<InterfaceValidationError>>(
    rule: bray_diagnostics::DiagnosticExecutableTemplateRule,
    subject: Option<bray_diagnostics::DiagnosticInterfaceSemanticSubject>,
) -> E {
    malformed(InterfaceMalformedCause::ExecutableTemplateRule { rule, subject })
}

/// Widens a wire slot to an index. Supported hosts have at least 32-bit pointers.
pub(super) fn slot_index(slot: u32) -> usize {
    usize::try_from(slot).expect("supported hosts have at least 32-bit pointers, so every u32 slot fits usize")
}

/// Interface tables that executable templates reference by slot, in wire order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TemplateTable {
    Type,
    ConstantValue,
    ConstantTerm,
    Substitution,
    TraitApplication,
    ImplementationInstance,
    DependencyContract,
}

impl TemplateTable {
    pub(crate) const COUNT: usize = 7;

    const ALL: [Self; Self::COUNT] = [
        Self::Type,
        Self::ConstantValue,
        Self::ConstantTerm,
        Self::Substitution,
        Self::TraitApplication,
        Self::ImplementationInstance,
        Self::DependencyContract,
    ];

    pub(crate) const fn index(self) -> usize {
        self as usize
    }

    /// Returns the interface field of this table's slots.
    pub(super) const fn field(self) -> crate::InterfaceValidationField {
        use crate::InterfaceValidationField as Field;

        match self {
            Self::Type => Field::Type,
            Self::ConstantValue => Field::ConstantValue,
            Self::ConstantTerm => Field::ConstantTerm,
            Self::Substitution => Field::Substitution,
            Self::TraitApplication => Field::TraitApplication,
            Self::ImplementationInstance => Field::ImplementationInstance,
            Self::DependencyContract => Field::DependencyContract,
        }
    }
}

/// Interface slots that one executable template references, so a consumer can
/// decode only their closure. Each table lists strictly increasing slots.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExecutableTemplateReferences {
    pub(crate) tables: [Vec<u32>; TemplateTable::COUNT],
}

impl ExecutableTemplateReferences {
    pub(super) fn write(&self, encoder: &mut WireEncoder) {
        for table in &self.tables {
            write_count(encoder, table.len());

            for slot in table {
                encoder.write_u32(*slot);
            }
        }
    }

    pub(super) fn read(
        reader: &mut WireReader<'_>,
        limits: InterfaceValidationLimits,
    ) -> Result<Self, InterfaceValidationError> {
        let mut references = Self::default();

        for (table, field) in references.tables.iter_mut().zip(TemplateTable::ALL.map(TemplateTable::field)) {
            let count = read_count(reader, limits, field)?;

            for _ in 0..count {
                table.push(read_u32(reader, field)?);
            }

            if let Some(pair) = table.windows(2).find(|pair| pair[0] >= pair[1]) {
                return Err(malformed(InterfaceMalformedCause::OrderingViolation {
                    field,
                    previous: u64::from(pair[0]),
                    actual: u64::from(pair[1]),
                }));
            }
        }

        Ok(references)
    }

    pub(crate) fn slots(&self, table: TemplateTable) -> &[u32] {
        &self.tables[table.index()]
    }
}

/// Maps a template's interface slots into the graph selected for that template.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExecutableTemplateSlots {
    pub(crate) tables: [std::collections::BTreeMap<u32, u32>; TemplateTable::COUNT],
}

impl ExecutableTemplateSlots {
    pub(crate) fn slot(&self, table: TemplateTable, slot: u32) -> Option<u32> {
        self.tables[table.index()].get(&slot).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::{ExecutableTemplateReferences, FORMAT_VERSION, TemplateTable, read_bool, read_count, read_optional};
    use crate::wire::{WireEncoder, WireReader};
    use crate::{
        ExecutableTemplateField, InterfaceLimit, InterfaceMalformedCause, InterfaceValidationContext,
        InterfaceValidationError, InterfaceValidationLimits,
    };

    #[test]
    fn executable_template_markers_preserve_invalid_discriminants() {
        let expected = |field: ExecutableTemplateField, raw: u32| InterfaceValidationError::Malformed {
            context: InterfaceValidationContext::ExecutableTemplate,
            cause: InterfaceMalformedCause::InvalidDiscriminant { field: field.into(), actual: u64::from(raw) },
        };

        let mut boolean = WireEncoder::new();

        boolean.write_u32(2);

        let mut boolean_reader = WireReader::new(boolean.bytes());

        assert_eq!(
            read_bool(&mut boolean_reader, ExecutableTemplateField::CallCleanup),
            Err(expected(ExecutableTemplateField::CallCleanup, 2))
        );

        let mut optional = WireEncoder::new();

        optional.write_u32(3);

        let mut optional_reader = WireReader::new(optional.bytes());

        assert_eq!(
            read_optional(&mut optional_reader, ExecutableTemplateField::PanicSource, |_| {
                Ok::<_, InterfaceValidationError>(())
            }),
            Err(expected(ExecutableTemplateField::PanicSource, 3))
        );
    }

    #[test]
    fn executable_template_counts_obey_graph_limits_before_allocation() {
        let mut encoder = WireEncoder::new();

        encoder.write_u32(2);

        let mut reader = WireReader::new(encoder.bytes());
        let limits = InterfaceValidationLimits::default().with_template_graph_size(1);

        assert_eq!(
            read_count(&mut reader, limits, ExecutableTemplateField::BlockCount),
            Err(InterfaceValidationError::ResourceLimitExceeded {
                limit: InterfaceLimit::TemplateGraphSize,
                actual: 2,
                maximum: 1,
            })
        );
    }

    #[test]
    fn template_references_round_trip_and_reject_unordered_slots() {
        let mut references = ExecutableTemplateReferences::default();

        references.tables[TemplateTable::Type.index()] = vec![0, 4, 9];
        references.tables[TemplateTable::DependencyContract.index()] = vec![2];

        let mut encoder = WireEncoder::new();

        references.write(&mut encoder);

        let mut reader = WireReader::new(encoder.bytes());
        let limits = InterfaceValidationLimits::default();

        assert_eq!(ExecutableTemplateReferences::read(&mut reader, limits), Ok(references.clone()));

        // Each table is canonical, so a repeated slot is an ordering violation.
        references.tables[TemplateTable::Type.index()] = vec![4, 4];

        let mut encoder = WireEncoder::new();

        references.write(&mut encoder);

        let mut reader = WireReader::new(encoder.bytes());

        assert_eq!(
            ExecutableTemplateReferences::read(&mut reader, limits),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::ExecutableTemplate,
                cause: InterfaceMalformedCause::OrderingViolation {
                    field: crate::InterfaceValidationField::Type,
                    previous: 4,
                    actual: 4,
                },
            })
        );
    }

    #[test]
    fn current_executable_template_format_is_version_one() {
        assert_eq!(FORMAT_VERSION, 1);
    }
}
