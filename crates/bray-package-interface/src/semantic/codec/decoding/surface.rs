use super::common::{decode_tag, validate_record_count};
use crate::semantic::codec::coherence::coherence_record_indexes;
use crate::semantic::codec::common::{
    SemanticDecodeContext, map_wire_error, read_count, read_string, read_symbol_reference, read_u32,
};
use crate::semantic::codec::record::RecordTable;
use crate::semantic::codec::traversal::decode_value;
use crate::semantic::model::{
    InterfaceImplementationRecord, InterfaceRuntimeRequirement, InterfaceSemantics, InterfaceSourceProvenance,
};
use crate::tag::WireTag;
use crate::wire::WireReader;
use crate::{InterfaceLimit, InterfaceValidationError, InterfaceValidationLimits, ValidatedInterfaceSection};
use bray_runtime_interface::{
    ExecutionLaneRequirement, PanicAbiIdentity, ProtectedAsyncFrameId, ProtectedFrameAbiVersions, RuntimeAbiVersion,
    RuntimeCapability, RuntimeRequirements,
};
use bray_target::TargetIdentity;

pub(super) struct ImplementationRecordTables<'bytes> {
    pub(super) implementations: RecordTable<'bytes>,
    pub(super) coherence: RecordTable<'bytes>,
}

pub(super) struct DecodedImplementationRecord {
    pub(super) implementation: InterfaceImplementationRecord,
    pub(super) coherence: Vec<u32>,
}

pub(super) fn decode_implementation_tables<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<ImplementationRecordTables<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());
    let implementations = RecordTable::read_from(&mut reader, context, section.tag())?;
    let coherence = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(section, [implementations.len(), coherence.len()])?;

    reader.finish().map_err(map_wire_error)?;

    Ok(ImplementationRecordTables { implementations, coherence })
}

pub(super) fn decode_implementations(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    let section_tag = section.tag();
    let tables = decode_implementation_tables(section, context)?;

    let implementations = tables
        .implementations
        .decode_all(context, |reader, context| decode_implementation_record(reader, limits, context))?;

    let coherence = tables.coherence.decode_all(context, decode_value)?;

    let coherence_by_implementation = coherence_record_indexes(&coherence);

    for (index, implementation) in implementations.iter().enumerate() {
        let expected = coherence_by_implementation
            .get(&implementation.implementation.implementation)
            .map_or(&[][..], Vec::as_slice);

        if implementation.coherence != expected {
            return Err(InterfaceValidationError::Malformed {
                context: crate::InterfaceValidationContext::Record { section: section_tag, index: index as u64 },
                cause: crate::InterfaceMalformedCause::DeclarationRule {
                    rule: bray_diagnostics::DiagnosticInterfaceDeclarationRule::ImplementationCoherenceMismatch,
                    subject: None,
                },
            });
        }
    }

    semantics.implementations = implementations
        .into_iter()
        .map(|implementation| implementation.implementation)
        .collect();

    semantics.coherence = coherence.into();

    Ok(())
}

pub(super) fn decode_implementation_record(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<DecodedImplementationRecord, InterfaceValidationError> {
    let implementation = decode_value(reader, context)?;

    let count = read_count(
        reader,
        limits,
        InterfaceLimit::RecordCount,
        crate::InterfaceValidationField::CoherenceIndex,
    )?;

    let mut coherence = context.allocate_items(reader, count)?;

    for _ in 0..count {
        coherence.push(read_u32(reader, crate::InterfaceValidationField::CoherenceIndex)?);
    }

    if let Some(pair) = coherence.windows(2).find(|pair| pair[0] >= pair[1]) {
        return Err(crate::semantic::codec::malformed(
            crate::InterfaceMalformedCause::OrderingViolation {
                field: crate::InterfaceValidationField::CoherenceIndex,
                previous: u64::from(pair[0]),
                actual: u64::from(pair[1]),
            },
        ));
    }

    Ok(DecodedImplementationRecord { implementation, coherence })
}

pub(super) struct TargetRecordTables<'bytes> {
    pub(super) targets: RecordTable<'bytes>,
    pub(super) abis: RecordTable<'bytes>,
    pub(super) runtimes: RecordTable<'bytes>,
}

pub(super) fn decode_target_tables<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<TargetRecordTables<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());

    let targets = RecordTable::read_from(&mut reader, context, section.tag())?;
    let abis = RecordTable::read_from(&mut reader, context, section.tag())?;
    let runtimes = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(section, [targets.len(), abis.len(), runtimes.len()])?;
    reader.finish().map_err(map_wire_error)?;

    Ok(TargetRecordTables { targets, abis, runtimes })
}

pub(super) fn decode_target_dependencies(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    let tables = decode_target_tables(section, context)?;

    let targets = tables.targets.decode_all(context, decode_value)?;
    let abis = tables.abis.decode_all(context, decode_value)?;

    let runtimes = tables
        .runtimes
        .decode_all(context, |reader, context| decode_runtime_record(reader, limits, context))?;

    semantics.target_dependencies = targets.into();
    semantics.abi_dependencies = abis.into();
    semantics.runtime_requirements = runtimes.into();

    Ok(())
}

pub(super) fn decode_runtime_record(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceRuntimeRequirement, InterfaceValidationError> {
    let owner = read_symbol_reference(reader, context)?;
    let frames = read_frames(reader, limits, context)?;

    let abi_version = read_version(reader)?;

    let frame_abi = match read_presence(reader, crate::InterfaceValidationField::FrameAbi)? {
        true => Some(ProtectedFrameAbiVersions::new(
            read_version(reader)?,
            read_version(reader)?,
            read_version(reader)?,
            read_version(reader)?,
            read_version(reader)?,
        )),
        false => None,
    };

    let target = TargetIdentity::try_new(read_string(reader, context)?).ok_or(crate::semantic::codec::malformed(
        crate::InterfaceMalformedCause::Missing {
            field: crate::InterfaceValidationField::TargetIdentity,
        },
    ))?;

    let panic_abi =
        PanicAbiIdentity::try_new(read_string(reader, context)?).ok_or(crate::semantic::codec::malformed(
            crate::InterfaceMalformedCause::Missing { field: crate::InterfaceValidationField::PanicAbi },
        ))?;

    let capabilities =
        read_tags::<RuntimeCapability>(crate::InterfaceValidationField::RuntimeCapability, reader, limits, context)?;

    let lanes = read_tags::<ExecutionLaneRequirement>(
        crate::InterfaceValidationField::ExecutionLaneRequirement,
        reader,
        limits,
        context,
    )?;

    Ok(InterfaceRuntimeRequirement::new(
        owner,
        frames,
        RuntimeRequirements::new(None, abi_version, frame_abi, target, panic_abi, [], capabilities, lanes),
    ))
}

fn read_frames(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Vec<ProtectedAsyncFrameId>, InterfaceValidationError> {
    let count = read_count(
        reader,
        limits,
        InterfaceLimit::RecordCount,
        crate::InterfaceValidationField::ProtectedFrame,
    )?;

    let mut frames: Vec<ProtectedAsyncFrameId> = context.allocate_items(reader, count)?;

    for index in 0..count {
        let bytes = reader.read_bytes(32).map_err(map_wire_error)?;
        let digest = <[u8; 32]>::try_from(bytes).expect("the reader returns exactly the requested 32 bytes");
        let frame = ProtectedAsyncFrameId::new(digest);

        if let Some(previous) = frames.last() {
            let field = crate::InterfaceValidationField::ProtectedFrame;
            let index = index as u64;

            let cause = match previous.cmp(&frame) {
                std::cmp::Ordering::Less => None,
                std::cmp::Ordering::Equal => Some(crate::InterfaceMalformedCause::DuplicateAt { field, index }),
                std::cmp::Ordering::Greater => {
                    Some(crate::InterfaceMalformedCause::OrderingViolationAt { field, index })
                }
            };

            if let Some(cause) = cause {
                return Err(crate::semantic::codec::malformed(cause));
            }
        }

        frames.push(frame);
    }

    Ok(frames)
}

fn read_presence(
    reader: &mut WireReader<'_>,
    field: crate::InterfaceValidationField,
) -> Result<bool, InterfaceValidationError> {
    let raw = read_u32(reader, field)?;

    match raw {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(crate::semantic::codec::invalid_discriminant(
            crate::InterfaceValidationField::RuntimeRequirements,
            raw,
        )),
    }
}

fn read_version(reader: &mut WireReader<'_>) -> Result<RuntimeAbiVersion, InterfaceValidationError> {
    let major = read_version_part(reader)?;
    let minor = read_version_part(reader)?;

    Ok(RuntimeAbiVersion::new(major, minor))
}

fn read_version_part(reader: &mut WireReader<'_>) -> Result<u16, InterfaceValidationError> {
    let field = crate::InterfaceValidationField::RuntimeAbiVersion;
    let raw = read_u32(reader, field)?;

    u16::try_from(raw).map_err(|_| {
        crate::semantic::codec::malformed(crate::InterfaceMalformedCause::NumericOverflow {
            field,
            value: u64::from(raw),
            target: crate::InterfaceIntegerTarget::U16,
        })
    })
}

/// Reads a strictly increasing set of wire tags.
fn read_tags<T: WireTag + Ord>(
    field: crate::InterfaceValidationField,
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Vec<T>, InterfaceValidationError> {
    let count = read_count(reader, limits, InterfaceLimit::RecordCount, field)?;
    let mut values: Vec<T> = context.allocate_items(reader, count)?;

    for index in 0..count {
        let raw = read_u32(reader, field)?;
        let value = decode_tag(field, raw)?;

        // The set is canonical in the order of the tag's meaning, which the encoder sorts by.
        if let Some(previous) = values.last() {
            let cause = match previous.cmp(&value) {
                std::cmp::Ordering::Less => None,
                std::cmp::Ordering::Equal => {
                    Some(crate::InterfaceMalformedCause::Duplicate { field, index: u64::from(raw) })
                }
                std::cmp::Ordering::Greater => {
                    Some(crate::InterfaceMalformedCause::OrderingViolationAt { field, index: index as u64 })
                }
            };

            if let Some(cause) = cause {
                return Err(crate::semantic::codec::malformed(cause));
            }
        }

        values.push(value);
    }

    Ok(values)
}

pub(super) fn decode_provenance(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    let count = usize::try_from(section.record_count()).map_err(|_| {
        crate::semantic::codec::malformed(crate::InterfaceMalformedCause::NumericOverflow {
            field: crate::InterfaceValidationField::RecordCount,
            value: section.record_count(),
            target: crate::InterfaceIntegerTarget::Usize,
        })
    })?;

    limits.check(InterfaceLimit::RecordCount, section.record_count())?;

    let mut reader = WireReader::new(section.bytes());
    let mut values = context.allocate_items(&reader, count)?;

    for _ in 0..count {
        let symbol = read_symbol_reference(&mut reader, context)?;
        let document = read_string(&mut reader, context)?;

        let start = read_u32(&mut reader, crate::InterfaceValidationField::ProvenanceRange)?;
        let end = read_u32(&mut reader, crate::InterfaceValidationField::ProvenanceRange)?;

        let value = InterfaceSourceProvenance::try_new(symbol, document, start, end)
            .map_err(|rule| crate::semantic::codec::broken_declaration_rule(rule, None))?;

        values.push(value);
    }

    reader.finish().map_err(map_wire_error)?;

    semantics.provenance = values.into();

    Ok(())
}

#[cfg(test)]
mod tests {
    use bray_runtime_interface::RuntimeCapability;

    use crate::semantic::codec::common::SemanticDecodeContext;
    use crate::wire::{WireEncoder, WireReader};
    use crate::{
        InterfaceMalformedCause, InterfaceValidationError, InterfaceValidationField, InterfaceValidationLimits,
    };

    fn read(tags: &[u32]) -> Result<Vec<RuntimeCapability>, InterfaceValidationError> {
        let mut encoder = WireEncoder::new();

        encoder.write_u32(u32::try_from(tags.len()).expect("fixture tag count fits"));

        for tag in tags {
            encoder.write_u32(*tag);
        }

        let limits = InterfaceValidationLimits::default();

        super::read_tags(
            InterfaceValidationField::RuntimeCapability,
            &mut WireReader::new(encoder.bytes()),
            limits,
            &mut SemanticDecodeContext::new(limits),
        )
    }

    #[test]
    fn tag_sets_follow_the_order_of_their_meaning() {
        let field = InterfaceValidationField::RuntimeCapability;

        // Performance observation has wire tag 8 but sorts before cooperative execution, tag 1.
        assert_eq!(
            read(&[8, 1]),
            Ok(vec![
                RuntimeCapability::PerformanceObservation,
                RuntimeCapability::CooperativeExecution
            ])
        );

        assert_eq!(
            read(&[1, 8]),
            Err(crate::semantic::codec::malformed(
                InterfaceMalformedCause::OrderingViolationAt { field, index: 1 }
            ))
        );

        assert_eq!(
            read(&[2, 2]),
            Err(crate::semantic::codec::malformed(InterfaceMalformedCause::Duplicate {
                field,
                index: 2
            }))
        );
    }
}
