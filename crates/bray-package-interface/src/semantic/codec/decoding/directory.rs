use crate::semantic::codec::common::{SemanticDecodeContext, map_wire_error, read_symbol_reference, read_u32};
use crate::tag::WireTag;
use crate::wire::WireReader;
use crate::{
    InterfaceLimit, InterfaceSectionTag, InterfaceSemanticRecord, InterfaceSemanticRecordKind,
    InterfaceValidationError, InterfaceValidationLimits, ValidatedInterfaceSection,
};
use std::sync::Arc;

use crate::semantic::codec::index::SemanticDirectory;

pub(crate) fn decode_semantic_directory(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Arc<[InterfaceSemanticRecord]>, InterfaceValidationError> {
    let Some(index) = context.record_index().map(Arc::clone) else {
        return read_semantic_directory(section, limits, context);
    };

    let directory = index.directory.get_or_init(|| {
        let mut context = SemanticDecodeContext::new(limits);
        let records = read_semantic_directory(section, limits, &mut context)?;

        Ok(SemanticDirectory { records, budget: context.into_budget() })
    });

    let directory = match directory {
        Ok(directory) => directory,
        Err(failure) => return replay_failure(section, limits, context, failure),
    };

    if let Err(exceeded) = context.include_budget(&directory.budget) {
        return replay_failure(section, limits, context, &exceeded);
    }

    Ok(Arc::clone(&directory.records))
}

/// Replays a failed read with the query's budget, which reports the first typed failure that this query reaches.
fn replay_failure(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
    failure: &InterfaceValidationError,
) -> Result<Arc<[InterfaceSemanticRecord]>, InterfaceValidationError> {
    let replayed = read_semantic_directory(section, limits, context);

    assert!(
        replayed.is_err(),
        "a semantic directory read that failed with {failure:?} must fail again when replayed with the query budget"
    );

    replayed
}

pub(super) fn records_for_owner<'records>(
    directory: &'records [InterfaceSemanticRecord],
    owner: &crate::InterfaceSymbolReference,
    kind: InterfaceSemanticRecordKind,
) -> &'records [InterfaceSemanticRecord] {
    let key = (owner, kind);
    let start = directory.partition_point(|entry| (entry.owner(), entry.kind()) < key);

    let end = start + directory[start..].partition_point(|entry| (entry.owner(), entry.kind()) == key);

    &directory[start..end]
}

fn read_semantic_directory(
    section: ValidatedInterfaceSection<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Arc<[InterfaceSemanticRecord]>, InterfaceValidationError> {
    let count = usize::try_from(section.record_count()).map_err(|_| {
        crate::semantic::codec::malformed(crate::InterfaceMalformedCause::NumericOverflow {
            field: crate::InterfaceValidationField::RecordCount,
            value: section.record_count(),
            target: crate::InterfaceIntegerTarget::Usize,
        })
    })?;

    limits.check(InterfaceLimit::RecordCount, section.record_count())?;

    let mut reader = WireReader::new(section.bytes());
    let mut entries = context.allocate_items(&reader, count)?;

    for _ in 0..count {
        let owner = read_symbol_reference(&mut reader, context)?;

        let kind_raw = read_u32(&mut reader, crate::InterfaceValidationField::SemanticRecordKind)?;

        let kind = InterfaceSemanticRecordKind::from_wire(kind_raw).ok_or(
            crate::semantic::codec::invalid_discriminant(crate::InterfaceValidationField::SemanticRecordKind, kind_raw),
        )?;

        let section_raw = read_u32(&mut reader, crate::InterfaceValidationField::SectionTag)?;

        let section = InterfaceSectionTag::from_wire_value(section_raw).ok_or(
            crate::semantic::codec::invalid_discriminant(crate::InterfaceValidationField::SectionTag, section_raw),
        )?;

        let record = read_u32(&mut reader, crate::InterfaceValidationField::Index)?;

        entries.push(InterfaceSemanticRecord { owner, kind, section, record });
    }

    reader.finish().map_err(map_wire_error)?;

    if let Some(index) = entries.windows(2).position(|pair| pair[0] >= pair[1]) {
        let field = crate::InterfaceValidationField::SemanticDirectoryEntry;
        let index = index as u64 + 1;

        let cause = if entries[index as usize - 1] == entries[index as usize] {
            crate::InterfaceMalformedCause::DuplicateAt { field, index }
        } else {
            crate::InterfaceMalformedCause::OrderingViolationAt { field, index }
        };

        return Err(crate::semantic::codec::malformed(cause));
    }

    Ok(entries.into())
}

/// Names the first part of a semantic directory entry that differs from the entry the semantics require there.
pub(super) fn entry_mismatch(
    index: usize,
    actual: &crate::InterfaceSemanticRecord,
    expected: &crate::InterfaceSemanticRecord,
) -> InterfaceValidationError {
    use crate::tag::WireTag;

    let value_mismatch = |field, expected: u32, actual: u32| crate::InterfaceMalformedCause::ValueMismatch {
        field,
        expected: u64::from(expected),
        actual: u64::from(actual),
    };

    let cause = if actual.kind() != expected.kind() {
        value_mismatch(
            crate::InterfaceValidationField::SemanticRecordKind,
            expected.kind().to_wire(),
            actual.kind().to_wire(),
        )
    } else if actual.owner() != expected.owner() {
        crate::InterfaceMalformedCause::DeclarationRule {
            rule: bray_diagnostics::DiagnosticInterfaceDeclarationRule::DirectoryRecordOwner,
            subject: None,
        }
    } else if actual.section() != expected.section() {
        value_mismatch(
            crate::InterfaceValidationField::SectionTag,
            expected.section().wire_value(),
            actual.section().wire_value(),
        )
    } else {
        value_mismatch(crate::InterfaceValidationField::Index, expected.record(), actual.record())
    };

    InterfaceValidationError::Malformed {
        context: crate::InterfaceValidationContext::Record {
            section: crate::InterfaceSectionTag::SemanticRecordDirectory,
            index: index as u64,
        },
        cause,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::decode_semantic_directory;
    use crate::semantic::SemanticRecordIndex;
    use crate::semantic::codec::common::{SemanticDecodeContext, read_symbol_reference, write_symbol_reference};
    use crate::tag::WireTag;
    use crate::wire::{WireEncoder, WireReader};
    use crate::{
        InterfaceSectionTag, InterfaceSemanticRecordKind, InterfaceSymbolReference, InterfaceValidationLimits,
        ValidatedInterfaceSection,
    };

    #[test]
    fn shared_directory_keeps_query_allocation_and_external_reference_limits() {
        let owner = InterfaceSymbolReference::Dependency {
            dependency: crate::DependencyInterfaceId::new(0),
            key: crate::test_support::module_key(
                bray_symbols::PackageIdentity::try_new("example.dependency").expect("test package must be valid"),
                "module",
            ),
        };

        let mut encoder = WireEncoder::new();

        write_symbol_reference(&mut encoder, &owner);

        let reference_length = encoder.bytes().len();

        encoder.write_u32(InterfaceSemanticRecordKind::CallableSignature.to_wire());
        encoder.write_u32(InterfaceSectionTag::DeclarationSemantics.wire_value());
        encoder.write_u32(0);

        let section =
            ValidatedInterfaceSection::for_test(InterfaceSectionTag::SemanticRecordDirectory, 1, encoder.bytes());

        for limits in [
            InterfaceValidationLimits::default().with_decoded_allocation(4_096),
            InterfaceValidationLimits::default().with_external_reference_count(3),
        ] {
            let index = Arc::new(SemanticRecordIndex::default());
            let mut context = SemanticDecodeContext::with_index(limits, Arc::clone(&index));

            let first = decode_semantic_directory(section, limits, &mut context)
                .unwrap_or_else(|error| panic!("directory must decode: {error:?}"));

            let mut context = SemanticDecodeContext::with_index(limits, Arc::clone(&index));

            let second = decode_semantic_directory(section, limits, &mut context)
                .unwrap_or_else(|error| panic!("shared directory must decode: {error:?}"));

            assert!(Arc::ptr_eq(&first, &second));

            let mut raw = SemanticDecodeContext::new(limits);
            let mut cached = SemanticDecodeContext::with_index(limits, Arc::clone(&index));

            for context in [&mut raw, &mut cached] {
                if limits.maximum(crate::InterfaceLimit::DecodedAllocation) == 4_096 {
                    context.charge_items::<u8>(4_090).expect("prior allocation must fit");
                } else {
                    let mut reader = WireReader::new(&encoder.bytes()[..reference_length]);

                    read_symbol_reference(&mut reader, context)
                        .unwrap_or_else(|error| panic!("prior reference must decode: {error:?}"));
                }
            }

            let expected = decode_semantic_directory(section, limits, &mut raw);

            assert!(expected.is_err());

            assert_eq!(decode_semantic_directory(section, limits, &mut cached), expected);
        }
    }

    #[test]
    fn cached_directory_preserves_ordering_errors() {
        let mut encoder = WireEncoder::new();

        for _ in 0..2 {
            write_symbol_reference(
                &mut encoder,
                &InterfaceSymbolReference::Local(bray_symbols::InterfaceSymbolId::new(0)),
            );

            encoder.write_u32(InterfaceSemanticRecordKind::CallableSignature.to_wire());
            encoder.write_u32(InterfaceSectionTag::DeclarationSemantics.wire_value());
            encoder.write_u32(0);
        }

        let section =
            ValidatedInterfaceSection::for_test(InterfaceSectionTag::SemanticRecordDirectory, 2, encoder.bytes());

        let limits = InterfaceValidationLimits::default();
        let mut context = SemanticDecodeContext::new(limits);
        let expected = decode_semantic_directory(section, limits, &mut context);

        assert_eq!(
            expected,
            Err(crate::semantic::codec::malformed(crate::InterfaceMalformedCause::DuplicateAt {
                field: crate::InterfaceValidationField::SemanticDirectoryEntry,
                index: 1,
            }))
        );

        let index = Arc::new(SemanticRecordIndex::default());

        for _ in 0..2 {
            let mut context = SemanticDecodeContext::with_index(limits, Arc::clone(&index));

            assert_eq!(decode_semantic_directory(section, limits, &mut context), expected);
        }
    }

    #[test]
    fn directory_entry_mismatch_names_the_first_part_that_differs() {
        let local = |id| InterfaceSymbolReference::Local(bray_symbols::InterfaceSymbolId::new(id));

        let expected = crate::InterfaceSemanticRecord {
            owner: local(0),
            kind: InterfaceSemanticRecordKind::CallableSignature,
            section: InterfaceSectionTag::DeclarationSemantics,
            record: 4,
        };

        let differ = |change: fn(&mut crate::InterfaceSemanticRecord)| {
            let mut actual = expected.clone();

            change(&mut actual);

            match super::entry_mismatch(3, &actual, &expected) {
                crate::InterfaceValidationError::Malformed {
                    context:
                        crate::InterfaceValidationContext::Record {
                            section: InterfaceSectionTag::SemanticRecordDirectory,
                            index: 3,
                        },
                    cause,
                } => cause,
                error => panic!("a directory entry mismatch must name the directory record: {error:?}"),
            }
        };

        let value_mismatch = |field, expected: u32, actual: u32| crate::InterfaceMalformedCause::ValueMismatch {
            field,
            expected: u64::from(expected),
            actual: u64::from(actual),
        };

        assert_eq!(
            differ(|actual| actual.kind = InterfaceSemanticRecordKind::GenericDeclaration),
            value_mismatch(
                crate::InterfaceValidationField::SemanticRecordKind,
                InterfaceSemanticRecordKind::CallableSignature.to_wire(),
                InterfaceSemanticRecordKind::GenericDeclaration.to_wire(),
            )
        );

        assert_eq!(
            differ(|actual| actual.owner = InterfaceSymbolReference::Local(bray_symbols::InterfaceSymbolId::new(1))),
            crate::InterfaceMalformedCause::DeclarationRule {
                rule: bray_diagnostics::DiagnosticInterfaceDeclarationRule::DirectoryRecordOwner,
                subject: None,
            }
        );

        assert_eq!(
            differ(|actual| actual.section = InterfaceSectionTag::DeclarationTemplates),
            value_mismatch(
                crate::InterfaceValidationField::SectionTag,
                InterfaceSectionTag::DeclarationSemantics.wire_value(),
                InterfaceSectionTag::DeclarationTemplates.wire_value(),
            )
        );

        assert_eq!(
            differ(|actual| actual.record = 5),
            value_mismatch(crate::InterfaceValidationField::Index, 4, 5)
        );
    }
}
