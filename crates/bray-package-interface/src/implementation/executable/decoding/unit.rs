use bray_ir::{
    MirBlockId, MirBlockKind, MirExecutableTemplateId, MirImportedExecutableKey, MirOperationKind, MirSourceAnchor,
    MirStorageKind, MirTargetContract, MirUnit, MirUnitBuilder, MirUnitId, MirUnitKind,
};
use bray_source::{SourceId, SourceVersion, TextRange, TextSize, TextSpan};
use bray_symbols::AnySymbolId;

use crate::semantic::SemanticDecodeContext;
use crate::wire::WireReader;
use crate::{
    ExecutableTemplateField, ImportedSemantics, InterfaceExecutableTemplate, InterfaceMalformedCause,
    InterfaceSemanticInternError, InterfaceSymbolResolver, InterfaceValidationContext, InterfaceValidationError,
    InterfaceValidationField, InterfaceValidationLimits,
};

use super::super::support::{
    ExecutableTemplateReferences, ExecutableTemplateSlots, FORMAT_VERSION, broken_rule, malformed, read_count,
    read_optional, read_u32, slot_index, unknown_tag, wire_error,
};
use bray_diagnostics::DiagnosticExecutableTemplateRule as Rule;
use bray_diagnostics::DiagnosticInterfaceSemanticSubject as Subject;

/// Failure while reconstructing one imported executable template.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutableTemplateDecodeError {
    /// The encoded template violated its structural or package-interface validation contract.
    Validation(InterfaceValidationError),
    /// The encoded template referenced a symbol that the imported interface cannot supply as required.
    Semantic(InterfaceSemanticInternError),
}

/// Reads the interface slots that one executable template references.
pub fn executable_template_references(
    template: &InterfaceExecutableTemplate,
    limits: InterfaceValidationLimits,
) -> Result<ExecutableTemplateReferences, ExecutableTemplateDecodeError> {
    let mut reader = WireReader::new(template.payload());

    require_format_version(&mut reader)?;

    Ok(ExecutableTemplateReferences::read(&mut reader, limits)?)
}

/// Reconstructs one source-independent executable template for a consumer target.
/// `slots` maps the template's interface slots when `semantics` is a graph selected for it.
#[expect(clippy::too_many_arguments, reason = "decoding binds one payload to its exact semantic graph and consumer")]
pub fn decode_executable_template(
    template: &InterfaceExecutableTemplate,
    owner: AnySymbolId,
    unit: MirUnitId,
    target: MirTargetContract,
    semantics: &ImportedSemantics,
    slots: Option<&ExecutableTemplateSlots>,
    symbols: &impl InterfaceSymbolResolver,
    limits: InterfaceValidationLimits,
) -> Result<MirUnit, ExecutableTemplateDecodeError> {
    let mut decoder = Decoder {
        reader: WireReader::new(template.payload()),
        semantic: SemanticDecodeContext::in_context(limits, InterfaceValidationContext::ExecutableTemplate),
        semantics,
        slots,
        symbols,
        unit,
        owner,
        identity: template.identity(),
        target: target.profile().identity().clone(),
    };

    require_format_version(&mut decoder.reader)?;

    ExecutableTemplateReferences::read(&mut decoder.reader, limits)?;

    decoder.require_target(&target)?;

    let kind = decoder.unit_kind()?;
    let entry_slot = read_u32(&mut decoder.reader, ExecutableTemplateField::EntryBlock)?;

    let key =
        MirImportedExecutableKey::new(owner, template.identity()).with_platform_service(template.platform_service());

    let source = MirSourceAnchor::imported_executable(key);
    let target_abi = target.runtime_abi();

    let mut builder = MirUnitBuilder::for_imported_executable(
        bray_mir_construction::MirConstructionCapability::obtain(),
        unit,
        key,
        kind.clone(),
        target,
    );

    let block_count = decoder.count(ExecutableTemplateField::BlockCount)?;
    let mut block_records = decoder.items(block_count)?;
    let mut blocks = decoder.derived_items(block_count)?;

    decoder.charge_items::<bray_ir::MirBlock>(block_count)?;

    for slot in (0_u32..).take(block_count) {
        let kind = block_kind(read_u32(&mut decoder.reader, ExecutableTemplateField::BlockKind)?)?;

        // MIR enters every unit through an ordinary block.
        if slot == entry_slot {
            let entry = match kind {
                MirBlockKind::Ordinary => None,
                MirBlockKind::CleanupBroadcast => Some(ExecutableTemplateField::CleanupEntryBlock),
                MirBlockKind::LifecycleResolution => Some(ExecutableTemplateField::LifecycleEntryBlock),
            };

            if let Some(field) = entry {
                return Err(malformed(InterfaceMalformedCause::Unsupported { field: field.into() }));
            }
        }

        let parameter_slots = decoder.slots(ExecutableTemplateField::BlockParameter)?;
        let operation_slots = decoder.slots(ExecutableTemplateField::BlockOperation)?;

        let block = builder
            .push_block(source.clone(), kind)
            .expect("read_count bounds the block count to u32, so every block slot fits its MIR identity");

        blocks.push(block);

        block_records.push(BlockRecord { parameter_slots, operation_slots });
    }

    let storage_count = decoder.count(ExecutableTemplateField::StorageCount)?;
    let mut storages = decoder.items(storage_count)?;

    decoder.charge_items::<bray_ir::MirStorage>(storage_count)?;

    for _ in 0..storage_count {
        let kind = decoder.storage_kind()?;
        let ty = decoder.ty()?;

        let storage = builder
            .push_storage(source.clone(), kind, ty)
            .expect("read_count bounds the storage count to u32, so every storage slot fits its MIR identity");

        storages.push(storage);
    }

    let value_count = decoder.count(ExecutableTemplateField::ValueCount)?;
    let mut values = decoder.items(value_count)?;

    decoder.charge_items::<bray_ir::MirValue>(value_count)?;

    for _ in 0..value_count {
        let ty = decoder.ty()?;

        let field = ExecutableTemplateField::ValueOrigin;

        let origin = match read_u32(&mut decoder.reader, field)? {
            0 => ValueRecordOrigin::Block(read_u32(&mut decoder.reader, ExecutableTemplateField::ValueOrigin)?),
            1 => ValueRecordOrigin::Operation(read_u32(&mut decoder.reader, ExecutableTemplateField::ValueOrigin)?),
            other => return Err(unknown_tag(field, other)),
        };

        values.push(ValueRecord { ty, origin });
    }

    let operation_count = decoder.count(ExecutableTemplateField::OperationCount)?;
    let mut operations = decoder.items(operation_count)?;

    decoder.charge_items::<bray_ir::MirOperation>(operation_count)?;

    for _ in 0..operation_count {
        let result = read_optional(&mut decoder.reader, ExecutableTemplateField::OperationResult, |reader| {
            read_u32(reader, ExecutableTemplateField::OperationResult)
        })?;

        let kind = decoder.operation()?;

        let source = if matches!(kind, MirOperationKind::PanicReport(_)) {
            read_panic_source(&mut decoder.reader)?
        } else {
            None
        };

        operations.push(OperationRecord { result, kind, source });
    }

    let mut terminators = decoder.items(block_count)?;

    for _ in 0..block_count {
        terminators.push(decoder.terminator()?);
    }

    let frame = decoder.frame_descriptor()?;
    let cleanup_continuation = decoder.cleanup_continuation()?;
    let entry_checks = decoder.slots(ExecutableTemplateField::EntryCheck)?;

    let mut seen_parameters = decoder.derived_items(values.len())?;

    seen_parameters.resize(values.len(), false);

    let mut operation_owner_slots = decoder.derived_items(operation_count)?;

    operation_owner_slots.resize(operation_count, None);

    decoder
        .reader
        .finish()
        .map_err(|error| wire_error(InterfaceValidationField::Value, error))?;

    validate_block_parameters(&block_records, &values, seen_parameters)?;

    let operation_owners = operation_owners(&block_records, operation_owner_slots)?;

    validate_operation_results(&operations, &values)?;

    push_values_and_operations(&mut builder, &source, &blocks, &operation_owners, &operations, &values)?;

    for ((block, terminator), record) in blocks.iter().copied().zip(terminators).zip(&block_records) {
        validate_block_record(record)?;

        builder.set_terminator(block, source.clone(), terminator);
    }

    for slot in entry_checks {
        let field = ExecutableTemplateField::EntryCheck;
        let block = item(&blocks, field, slot)?;

        if !builder.ends_in_branch(block) {
            return Err(malformed(InterfaceMalformedCause::Unsupported { field: field.into() }));
        }

        builder.mark_entry_check(block);
    }

    if let Some(frame) = frame {
        validate_frame_descriptor(&kind, frame.frame(), frame.abi_version(), target_abi)?;

        builder.set_frame_descriptor(frame);
    }

    builder.set_cleanup_continuation(cleanup_continuation);

    let entry = item(&blocks, ExecutableTemplateField::EntryBlock, entry_slot)?;

    let unit = builder.finish(entry);

    unit.validate()
        .map_err(|error| malformed::<ExecutableTemplateDecodeError>(InterfaceMalformedCause::UnitRule(error)))?;

    Ok(unit)
}

struct BlockRecord {
    parameter_slots: Vec<u32>,
    operation_slots: Vec<u32>,
}

struct ValueRecord {
    ty: bray_symbols::TypeId,
    origin: ValueRecordOrigin,
}

enum ValueRecordOrigin {
    Block(u32),
    Operation(u32),
}

struct OperationRecord {
    result: Option<u32>,
    kind: MirOperationKind,
    source: Option<([u8; 32], TextSpan, SourceVersion)>,
}

fn read_panic_source(
    reader: &mut WireReader<'_>,
) -> Result<Option<([u8; 32], TextSpan, SourceVersion)>, ExecutableTemplateDecodeError> {
    let raw = read_optional(reader, ExecutableTemplateField::PanicSource, |reader| {
        Ok((
            reader
                .read_array::<32>()
                .map_err(|error| wire_error(ExecutableTemplateField::PanicSourceNamespace.into(), error))?,
            read_u32(reader, ExecutableTemplateField::PanicSourceFile)?,
            read_u32(reader, ExecutableTemplateField::PanicSourceRange)?,
            read_u32(reader, ExecutableTemplateField::PanicSourceRange)?,
            reader
                .read_u64()
                .map_err(|error| wire_error(ExecutableTemplateField::PanicSourceVersion.into(), error))?,
        ))
    })?;

    raw.map(|(namespace, source, start, end, version)| {
        // A raw source number names either a stored or a generated source, so rejection means a generated one.
        let source = SourceId::stored(source)
            .ok_or_else(|| broken_rule::<ExecutableTemplateDecodeError>(Rule::PanicSourceGenerated, None))?;

        if start > end {
            return Err(malformed(InterfaceMalformedCause::OrderingViolation {
                field: ExecutableTemplateField::PanicSourceRange.into(),
                previous: u64::from(start),
                actual: u64::from(end),
            }));
        }

        let start = TextSize::new(start);
        let end = TextSize::new(end);

        Ok((
            namespace,
            TextSpan::new(source, TextRange::new(start, end)),
            SourceVersion::new(version),
        ))
    })
    .transpose()
}

pub(super) struct Decoder<'data, 'semantics, R> {
    pub(super) reader: WireReader<'data>,
    pub(super) semantic: SemanticDecodeContext,
    pub(super) semantics: &'semantics ImportedSemantics,
    // A selected graph renumbers the interface slots that the template encodes.
    pub(super) slots: Option<&'semantics ExecutableTemplateSlots>,
    pub(super) symbols: &'semantics R,
    pub(super) unit: MirUnitId,
    pub(super) owner: AnySymbolId,
    pub(super) identity: MirExecutableTemplateId,
    target: bray_target::TargetIdentity,
}

fn require_format_version(reader: &mut WireReader<'_>) -> Result<(), InterfaceValidationError> {
    let version = read_u32(reader, ExecutableTemplateField::FormatVersion)?;

    if version != FORMAT_VERSION {
        return Err(malformed(InterfaceMalformedCause::ValueMismatch {
            field: ExecutableTemplateField::FormatVersion.into(),
            expected: u64::from(FORMAT_VERSION),
            actual: u64::from(version),
        }));
    }

    Ok(())
}

/// Checks that a frame descriptor describes this unit's protected frame under the consumer's runtime ABI.
///
/// The unit builder requires a descriptor for the unit's own frame, so this check runs before the descriptor is set.
fn validate_frame_descriptor(
    kind: &MirUnitKind,
    frame: bray_runtime_interface::ProtectedAsyncFrameId,
    actual: bray_runtime_interface::RuntimeAbiVersion,
    target_abi: bray_runtime_interface::RuntimeAbiVersion,
) -> Result<(), ExecutableTemplateDecodeError> {
    match kind {
        MirUnitKind::ProtectedAsyncFrame(unit_frame) if *unit_frame == frame => {}
        MirUnitKind::ProtectedAsyncFrame(_) => {
            return Err(broken_rule(Rule::FrameDescriptorOtherFrame, None));
        }
        MirUnitKind::Synchronous | MirUnitKind::ExecutableHost(_) => {
            return Err(malformed(InterfaceMalformedCause::Unsupported {
                field: ExecutableTemplateField::FrameDescriptor.into(),
            }));
        }
    }

    for (field, expected, actual) in [
        (
            ExecutableTemplateField::FrameDescriptorRuntimeMajorVersion,
            target_abi.major(),
            actual.major(),
        ),
        (
            ExecutableTemplateField::FrameDescriptorRuntimeMinorVersion,
            target_abi.minor(),
            actual.minor(),
        ),
    ] {
        if expected != actual {
            return Err(malformed(InterfaceMalformedCause::ValueMismatch {
                field: field.into(),
                expected: u64::from(expected),
                actual: u64::from(actual),
            }));
        }
    }

    Ok(())
}

fn operation_owners(
    blocks: &[BlockRecord],
    mut owners: Vec<Option<u32>>,
) -> Result<Vec<u32>, ExecutableTemplateDecodeError> {
    let available = owners.len() as u64;

    for (block, record) in (0_u32..).zip(blocks) {
        for &operation in &record.operation_slots {
            let owner = owners.get_mut(slot_index(operation)).ok_or_else(|| {
                malformed::<ExecutableTemplateDecodeError>(InterfaceMalformedCause::InvalidReference {
                    field: ExecutableTemplateField::BlockOperation.into(),
                    index: u64::from(operation),
                    available,
                })
            })?;

            if owner.replace(block).is_some() {
                return Err(malformed(InterfaceMalformedCause::Duplicate {
                    field: ExecutableTemplateField::BlockOperation.into(),
                    index: u64::from(operation),
                }));
            }
        }
    }

    (0_u64..)
        .zip(owners)
        .map(|(operation, owner)| {
            owner.ok_or_else(|| {
                malformed(InterfaceMalformedCause::MissingAt {
                    field: ExecutableTemplateField::OperationOwner.into(),
                    index: operation,
                })
            })
        })
        .collect()
}

fn validate_block_parameters(
    blocks: &[BlockRecord],
    values: &[ValueRecord],
    mut seen: Vec<bool>,
) -> Result<(), ExecutableTemplateDecodeError> {
    for (block, record) in (0_u32..).zip(blocks) {
        for &parameter in &record.parameter_slots {
            let value = values.get(slot_index(parameter)).ok_or_else(|| {
                malformed::<ExecutableTemplateDecodeError>(InterfaceMalformedCause::InvalidReference {
                    field: ExecutableTemplateField::BlockParameter.into(),
                    index: u64::from(parameter),
                    available: values.len() as u64,
                })
            })?;

            match value.origin {
                ValueRecordOrigin::Block(owner) if owner != block => {
                    return Err(malformed(InterfaceMalformedCause::ValueMismatch {
                        field: ExecutableTemplateField::BlockParameterOwner.into(),
                        expected: u64::from(block),
                        actual: u64::from(owner),
                    }));
                }
                ValueRecordOrigin::Block(_) => {}
                ValueRecordOrigin::Operation(_) => {
                    return Err(broken_rule(Rule::BlockParameterFromOperation, Some(Subject::Value(parameter))));
                }
            }

            if std::mem::replace(&mut seen[slot_index(parameter)], true) {
                return Err(malformed(InterfaceMalformedCause::Duplicate {
                    field: ExecutableTemplateField::BlockParameter.into(),
                    index: u64::from(parameter),
                }));
            }
        }
    }

    // Every listed parameter was checked to be block-defined, so only unlisted block values remain.
    if let Some(value) = (0_u64..).zip(values.iter().zip(seen)).find_map(|(slot, (value, seen))| {
        (matches!(value.origin, ValueRecordOrigin::Block(_)) && !seen).then_some(slot)
    }) {
        return Err(malformed(InterfaceMalformedCause::MissingAt {
            field: ExecutableTemplateField::BlockParameter.into(),
            index: value,
        }));
    }

    Ok(())
}

/// Checks that operation results and operation-defined values name each other, in increasing operation order.
fn validate_operation_results(
    operations: &[OperationRecord],
    values: &[ValueRecord],
) -> Result<(), ExecutableTemplateDecodeError> {
    let mut previous = None;

    for (value_slot, value) in (0_u32..).zip(values) {
        let ValueRecordOrigin::Operation(operation) = value.origin else {
            continue;
        };

        let record = operations.get(slot_index(operation)).ok_or_else(|| {
            malformed::<ExecutableTemplateDecodeError>(InterfaceMalformedCause::InvalidReference {
                field: ExecutableTemplateField::ValueOrigin.into(),
                index: u64::from(operation),
                available: operations.len() as u64,
            })
        })?;

        if let Some(previous) = previous.replace(operation)
            && previous >= operation
        {
            return Err(malformed(InterfaceMalformedCause::OrderingViolation {
                field: ExecutableTemplateField::ValueOrigin.into(),
                previous: u64::from(previous),
                actual: u64::from(operation),
            }));
        }

        match record.result {
            Some(result) if result == value_slot => {}
            Some(result) => {
                return Err(malformed(InterfaceMalformedCause::ValueMismatch {
                    field: ExecutableTemplateField::OperationResult.into(),
                    expected: u64::from(value_slot),
                    actual: u64::from(result),
                }));
            }
            None => {
                return Err(malformed(InterfaceMalformedCause::MissingAt {
                    field: ExecutableTemplateField::OperationResult.into(),
                    index: u64::from(operation),
                }));
            }
        }
    }

    for (operation, record) in (0_u32..).zip(operations) {
        let Some(result) = record.result else {
            continue;
        };

        let value = values.get(slot_index(result)).ok_or_else(|| {
            malformed::<ExecutableTemplateDecodeError>(InterfaceMalformedCause::InvalidReference {
                field: ExecutableTemplateField::OperationResult.into(),
                index: u64::from(result),
                available: values.len() as u64,
            })
        })?;

        match value.origin {
            ValueRecordOrigin::Operation(origin) if origin == operation => {}
            ValueRecordOrigin::Operation(origin) => {
                return Err(malformed(InterfaceMalformedCause::ValueMismatch {
                    field: ExecutableTemplateField::ValueOrigin.into(),
                    expected: u64::from(operation),
                    actual: u64::from(origin),
                }));
            }
            ValueRecordOrigin::Block(_) => {
                return Err(broken_rule(Rule::OperationResultFromBlock, Some(Subject::Operation(operation))));
            }
        }
    }

    Ok(())
}

// Values and operations share construction order because SSA definitions can be block inputs.
fn push_values_and_operations(
    builder: &mut MirUnitBuilder,
    source: &MirSourceAnchor,
    blocks: &[MirBlockId],
    operation_owners: &[u32],
    operations: &[OperationRecord],
    values: &[ValueRecord],
) -> Result<(), ExecutableTemplateDecodeError> {
    let mut next_operation = 0;

    for (value_slot, value) in (0_u32..).zip(values) {
        let id = match value.origin {
            ValueRecordOrigin::Block(block_slot) => {
                let block = item(blocks, ExecutableTemplateField::ValueOrigin, block_slot)?;

                builder
                    .push_block_parameter(block, source.clone(), value.ty)
                    .expect("read_count bounds the value count to u32, so every value slot fits its MIR identity")
            }
            ValueRecordOrigin::Operation(operation_slot) => {
                let operation = slot_index(operation_slot);

                while next_operation < operation {
                    push_operation(builder, source, blocks, operation_owners, operations, next_operation, None);

                    next_operation += 1;
                }

                next_operation += 1;

                push_operation(builder, source, blocks, operation_owners, operations, operation, Some(value.ty))
                    .result()
                    .expect("an operation pushed with a result type commits a result value")
            }
        };

        assert_eq!(id.slot(), value_slot, "the builder numbers values in push order");
    }

    while next_operation < operations.len() {
        push_operation(builder, source, blocks, operation_owners, operations, next_operation, None);

        next_operation += 1;
    }

    Ok(())
}

// validate_operation_results establishes that `result_type` is present exactly when the record has a result.
fn push_operation(
    builder: &mut MirUnitBuilder,
    source: &MirSourceAnchor,
    blocks: &[MirBlockId],
    owners: &[u32],
    operations: &[OperationRecord],
    operation: usize,
    result_type: Option<bray_symbols::TypeId>,
) -> bray_ir::MirOperationCommit {
    let record = &operations[operation];

    assert_eq!(
        record.result.is_some(),
        result_type.is_some(),
        "validated operation {operation} must be pushed with its result value"
    );

    let owner = blocks[slot_index(owners[operation])];

    let source = match record.source {
        Some((namespace, span, version)) => {
            let MirSourceAnchor::ImportedExecutable(key) = source else {
                panic!("imported operation must use its imported executable source");
            };

            MirSourceAnchor::imported_source(*key, namespace, span, version)
        }
        None => source.clone(),
    };

    let commit = builder
        .push_operation(owner, source, record.kind.clone(), result_type)
        .expect("read_count bounds the operation count to u32, so every operation slot fits its MIR identity");

    assert_eq!(
        slot_index(commit.operation().slot()),
        operation,
        "the builder numbers operations in push order"
    );

    commit
}

fn validate_block_record(record: &BlockRecord) -> Result<(), ExecutableTemplateDecodeError> {
    for (slots, field) in [
        (&record.parameter_slots, ExecutableTemplateField::BlockParameter),
        (&record.operation_slots, ExecutableTemplateField::BlockOperation),
    ] {
        if let Some(pair) = slots.windows(2).find(|pair| pair[0] >= pair[1]) {
            return Err(malformed(InterfaceMalformedCause::OrderingViolation {
                field: field.into(),
                previous: u64::from(pair[0]),
                actual: u64::from(pair[1]),
            }));
        }
    }

    Ok(())
}

fn block_kind(raw: u32) -> Result<MirBlockKind, ExecutableTemplateDecodeError> {
    match raw {
        0 => Ok(MirBlockKind::Ordinary),
        1 => Ok(MirBlockKind::CleanupBroadcast),
        2 => Ok(MirBlockKind::LifecycleResolution),
        other => Err(unknown_tag(ExecutableTemplateField::BlockKind, other)),
    }
}

fn item<T: Copy>(items: &[T], field: ExecutableTemplateField, slot: u32) -> Result<T, ExecutableTemplateDecodeError> {
    items.get(slot_index(slot)).copied().ok_or_else(|| {
        malformed(InterfaceMalformedCause::InvalidReference {
            field: field.into(),
            index: u64::from(slot),
            available: items.len() as u64,
        })
    })
}

impl From<InterfaceValidationError> for ExecutableTemplateDecodeError {
    fn from(error: InterfaceValidationError) -> Self {
        Self::Validation(error)
    }
}

impl From<InterfaceSemanticInternError> for ExecutableTemplateDecodeError {
    fn from(error: InterfaceSemanticInternError) -> Self {
        Self::Semantic(error)
    }
}

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn count(&mut self, field: ExecutableTemplateField) -> Result<usize, InterfaceValidationError> {
        read_count(&mut self.reader, self.semantic.limits(), field)
    }

    pub(super) fn items<T>(&mut self, count: usize) -> Result<Vec<T>, ExecutableTemplateDecodeError> {
        self.semantic.allocate_items(&self.reader, count).map_err(Into::into)
    }

    fn derived_items<T>(&mut self, count: usize) -> Result<Vec<T>, ExecutableTemplateDecodeError> {
        self.semantic.allocate_derived_items(count).map_err(Into::into)
    }

    pub(super) fn charge_items<T>(&mut self, count: usize) -> Result<(), ExecutableTemplateDecodeError> {
        self.semantic.charge_items::<T>(count).map_err(Into::into)
    }

    fn require_target(&mut self, target: &MirTargetContract) -> Result<(), ExecutableTemplateDecodeError> {
        let actual = self
            .reader
            .read_array::<32>()
            .map_err(|error| wire_error(ExecutableTemplateField::TargetContract.into(), error))?;

        let expected = target.compatibility_digest();

        if actual != expected {
            return Err(InterfaceValidationError::ExecutableTemplateTargetMismatch { expected, actual }.into());
        }

        Ok(())
    }

    fn unit_kind(&mut self) -> Result<MirUnitKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::UnitKind;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirUnitKind::Synchronous),
            1 => Ok(MirUnitKind::ProtectedAsyncFrame(self.frame_id()?)),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn storage_kind(&mut self) -> Result<MirStorageKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::StorageKind;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirStorageKind::Parameter(read_u32(
                &mut self.reader,
                ExecutableTemplateField::StorageParameter,
            )?)),
            10 => Ok(MirStorageKind::BorrowedParameter(read_u32(
                &mut self.reader,
                ExecutableTemplateField::StorageParameter,
            )?)),
            1 => Ok(MirStorageKind::Local),
            2 => Ok(MirStorageKind::Temporary),
            11 => Ok(MirStorageKind::BroadcastLocal),
            12 => Ok(MirStorageKind::FrameCompletion),
            3 => Ok(MirStorageKind::Return),
            4 => Ok(MirStorageKind::InactiveFrame),
            5 => Ok(MirStorageKind::CurrentFrame),
            6 => Ok(MirStorageKind::CurrentTask),
            7 => Ok(MirStorageKind::ChildTask),
            tag @ (8 | 9) => {
                let declaration = self.exact_symbol::<bray_symbols::StaticSymbolId>()?;
                let substitution = self.substitution()?;
                let witness_count = self.count(ExecutableTemplateField::WitnessCount)?;
                let mut witnesses = self.items(witness_count)?;

                for _ in 0..witness_count {
                    witnesses.push(self.implementation()?);
                }

                let reference = bray_symbols::StaticReferenceSelection::open(bray_symbols::StaticInstanceKey::new(
                    declaration,
                    substitution,
                    witnesses,
                    self.target.clone(),
                ));

                Ok(if tag == 8 {
                    MirStorageKind::Static(reference)
                } else {
                    MirStorageKind::NativeStatic(reference)
                })
            }
            other => Err(unknown_tag(field, other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_source::{SourceVersion, TextSpan};
    use bray_symbols::{SemanticDecoder, SemanticValueStore, SymbolIds};

    use super::{BlockRecord, ExecutableTemplateDecodeError, ValueRecord, ValueRecordOrigin};
    use crate::wire::{WireEncoder, WireReader};
    use crate::{
        ExecutableTemplateField, ExecutableTemplateSlots, InterfaceMalformedCause, InterfaceSemanticInternError,
        InterfaceSymbolReference, InterfaceValidationContext, InterfaceValidationError,
    };

    struct ProjectionSymbols(bray_symbols::AnySymbolId);

    impl crate::InterfaceSymbolResolver for ProjectionSymbols {
        fn resolve(&self, reference: &crate::InterfaceSymbolReference) -> Option<bray_symbols::AnySymbolId> {
            (*reference == crate::InterfaceSymbolReference::Local(bray_symbols::InterfaceSymbolId::new(0)))
                .then_some(self.0)
        }

        fn symbol_key(&self, _: &crate::InterfaceSymbolReference) -> Option<bray_symbols::SymbolKey> {
            None
        }
    }

    impl super::super::super::encoding::ExecutableTemplateEncodeContext for ProjectionSymbols {
        type Error = ();

        fn source_text(&self, _: bray_declarations::SyntaxAnchor) -> (TextSpan, SourceVersion) {
            unreachable!("projections have no source")
        }

        fn type_id(&mut self, _: bray_symbols::TypeId) -> Result<crate::InterfaceTypeId, ()> {
            Err(())
        }
        fn constant_value_id(
            &mut self,
            _: bray_symbols::ConstantValueId,
        ) -> Result<crate::InterfaceConstantValueId, ()> {
            Err(())
        }
        fn constant_term_id(&mut self, _: bray_symbols::ConstantTermId) -> Result<crate::InterfaceConstantTermId, ()> {
            Err(())
        }
        fn substitution_id(
            &mut self,
            _: bray_symbols::GenericSubstitutionId,
        ) -> Result<crate::InterfaceGenericSubstitutionId, ()> {
            Err(())
        }
        fn trait_application_id(
            &mut self,
            _: bray_symbols::TraitApplicationId,
        ) -> Result<crate::InterfaceTraitApplicationId, ()> {
            Err(())
        }
        fn implementation_instance_id(
            &mut self,
            _: bray_symbols::ImplementationInstanceId,
        ) -> Result<crate::InterfaceImplementationInstanceId, ()> {
            Err(())
        }
        fn nested_executable_id(
            &mut self,
            _: &bray_bound_tree::BoundUnitKey,
        ) -> Result<bray_ir::MirExecutableTemplateId, ()> {
            Err(())
        }

        fn symbol_reference(&mut self, id: bray_symbols::AnySymbolId) -> Result<crate::InterfaceSymbolReference, ()> {
            if id != self.0 {
                return Err(());
            }

            Ok(crate::InterfaceSymbolReference::Local(bray_symbols::InterfaceSymbolId::new(0)))
        }
    }

    fn decode_projection(
        bytes: &[u8],
        symbols: &ProjectionSymbols,
    ) -> Result<bray_ir::MirProjectionKind, ExecutableTemplateDecodeError> {
        let values = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        decode_with(bytes, symbols, &values, None, |decoder| decoder.projection_kind())
    }

    /// Decodes one value beside an interface whose only record is an empty dependency contract.
    fn decode_with<T>(
        bytes: &[u8],
        symbols: &ProjectionSymbols,
        values: &SemanticValueStore,
        slots: Option<&ExecutableTemplateSlots>,
        decode: impl FnOnce(&mut super::Decoder<'_, '_, ProjectionSymbols>) -> Result<T, ExecutableTemplateDecodeError>,
    ) -> Result<T, ExecutableTemplateDecodeError> {
        let semantics = crate::InterfaceSemantics::new()
            .with_values([], [], [])
            .intern(values, symbols)
            .expect("fixture `intern` call must succeed");

        decode(&mut super::Decoder {
            reader: crate::wire::WireReader::new(bytes),
            semantic: crate::semantic::SemanticDecodeContext::in_context(
                crate::InterfaceValidationLimits::default(),
                InterfaceValidationContext::ExecutableTemplate,
            ),
            semantics: &semantics,
            slots,
            symbols,
            unit: bray_ir::MirUnitId::new(1),
            owner: symbols.0,
            identity: bray_ir::MirExecutableTemplateId::new(0),
            target: bray_target::TargetIdentity::try_new("x86_64-pc-windows-msvc")
                .expect("fixture target identity must be valid"),
        })
    }

    #[test]
    fn call_phases_keep_unwinding_and_execution_promises() {
        use bray_symbols::{
            CallableExecutionPromise, CallablePhaseBehavior, CallablePhaseBehaviors, ExecutionProperty,
            PredicateSemanticSummary,
        };

        let values = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let behavior = CallablePhaseBehavior::empty()
            .with_may_unwind(false)
            .with_execution_properties([ExecutionProperty::Total]);

        let entry = PredicateSemanticSummary::new();

        let phases = CallablePhaseBehaviors::synchronous(behavior)
            .with_predicates([entry], [entry])
            .with_execution_promises([CallableExecutionPromise::new(
                [entry],
                [ExecutionProperty::Pure],
            )]);

        let mut symbols =
            ProjectionSymbols(bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(7)).into());

        let bytes = super::super::super::encoding::encode_phases_for_test(&phases, &mut symbols)
            .expect("fixture phases must encode");

        assert_eq!(
            decode_with(&bytes, &symbols, &values, None, |decoder| decoder.phase_behaviors()),
            Ok(Some(phases))
        );
    }

    #[test]
    fn hidden_union_member_projections_round_trip_without_field_symbol_references() {
        let variant = bray_symbols::UnionVariantSymbolId::from_symbol_id(bray_symbols::SymbolId::new(7));

        let mut symbols = ProjectionSymbols(variant.into());

        for ordinal in [0, 3, u32::MAX] {
            let projection = bray_ir::MirProjectionKind::ActiveUnionPayloadElement {
                variant,
                ordinal: bray_symbols::SymbolOrdinal::new(ordinal),
            };

            let bytes = super::super::super::encoding::encode_projection_for_test(&projection, &mut symbols)
                .expect("fixture `super::super::super::encoding::encode_projection_for_test` call must succeed");

            assert_eq!(decode_projection(&bytes, &symbols), Ok(projection));

            assert!(matches!(
                decode_projection(&bytes[..bytes.len() - 1], &symbols),
                Err(ExecutableTemplateDecodeError::Validation(
                    crate::InterfaceValidationError::Truncated { expected_length: 4, actual_length: 3, .. }
                ))
            ));

            let wrong_kind = ProjectionSymbols(
                bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(8)).into(),
            );

            assert_eq!(
                decode_projection(&bytes, &wrong_kind),
                Err(ExecutableTemplateDecodeError::Semantic(
                    InterfaceSemanticInternError::InvalidSymbolKind(InterfaceSymbolReference::Local(
                        bray_symbols::InterfaceSymbolId::new(0)
                    ))
                ))
            );
        }
    }

    fn words(values: &[u32]) -> Vec<u8> {
        let mut encoder = WireEncoder::new();

        for value in values {
            encoder.write_u32(*value);
        }

        encoder.into_bytes()
    }

    fn template_error(cause: InterfaceMalformedCause) -> ExecutableTemplateDecodeError {
        ExecutableTemplateDecodeError::Validation(InterfaceValidationError::Malformed {
            context: InterfaceValidationContext::ExecutableTemplate,
            cause,
        })
    }

    /// Decodes with a symbol table that resolves nothing the tests reference.
    fn decode_words<T>(
        words: &[u32],
        slots: Option<&ExecutableTemplateSlots>,
        decode: impl FnOnce(&mut super::Decoder<'_, '_, ProjectionSymbols>) -> Result<T, ExecutableTemplateDecodeError>,
    ) -> Result<T, ExecutableTemplateDecodeError> {
        let values = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let symbols =
            ProjectionSymbols(bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(7)).into());

        decode_with(&self::words(words), &symbols, &values, slots, decode)
    }

    #[test]
    fn unknown_tags_report_their_field_and_raw_value() {
        assert_eq!(
            super::block_kind(9),
            Err(template_error(InterfaceMalformedCause::InvalidDiscriminant {
                field: ExecutableTemplateField::BlockKind.into(),
                actual: 9,
            }))
        );

        // Runtime roles index a closed table rather than matching a tag.
        assert_eq!(
            decode_words(&[u32::MAX], None, |decoder| decoder.runtime_reference()),
            Err(template_error(InterfaceMalformedCause::InvalidDiscriminant {
                field: ExecutableTemplateField::RuntimeRole.into(),
                actual: u64::from(u32::MAX),
            }))
        );
    }

    #[test]
    fn format_version_mismatch_reports_both_versions() {
        let bytes = words(&[2]);

        assert_eq!(
            super::require_format_version(&mut WireReader::new(&bytes)),
            Err(InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::ExecutableTemplate,
                cause: InterfaceMalformedCause::ValueMismatch {
                    field: ExecutableTemplateField::FormatVersion.into(),
                    expected: 1,
                    actual: 2,
                },
            })
        );
    }

    #[test]
    fn interface_slots_report_missing_and_undeclared_references() {
        // The fixture graph holds no types.
        assert_eq!(
            decode_words(&[5], None, |decoder| decoder.ty()),
            Err(template_error(InterfaceMalformedCause::InvalidReference {
                field: crate::InterfaceValidationField::Type,
                index: 5,
                available: 0,
            }))
        );

        // A selected graph maps only the slots that the template declares.
        assert_eq!(
            decode_words(&[5], Some(&ExecutableTemplateSlots::default()), |decoder| decoder.ty()),
            Err(template_error(InterfaceMalformedCause::UndeclaredReference {
                field: crate::InterfaceValidationField::Type,
                index: 5,
            }))
        );
    }

    #[test]
    fn truncated_reads_report_the_template_field_and_offset() {
        let mut bytes = words(&[0]);

        bytes.pop();

        assert_eq!(
            decode_with(
                &bytes,
                &ProjectionSymbols(
                    bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(7)).into()
                ),
                &SemanticValueStore::try_new().expect("fixture semantic value store must be valid"),
                None,
                |decoder| decoder.runtime_version(),
            ),
            Err(ExecutableTemplateDecodeError::Validation(InterfaceValidationError::Truncated {
                context: InterfaceValidationContext::ExecutableTemplate,
                field: crate::InterfaceValidationField::RuntimeAbiVersion,
                offset: 2,
                expected_length: 2,
                actual_length: 1,
            }))
        );

        // Every 32-bit read names the field it reads.
        assert_eq!(
            decode_words(&[], None, |decoder| decoder.block_id()),
            Err(ExecutableTemplateDecodeError::Validation(InterfaceValidationError::Truncated {
                context: InterfaceValidationContext::ExecutableTemplate,
                field: ExecutableTemplateField::BlockSlot.into(),
                offset: 0,
                expected_length: 4,
                actual_length: 0,
            }))
        );
    }

    #[test]
    fn symbol_reference_failures_name_the_executable_template() {
        // The shared symbol-reference codec reads shape 9 from the template payload.
        assert_eq!(
            decode_words(&[9], None, |decoder| decoder.exact_symbol::<bray_symbols::FunctionSymbolId>()),
            Err(template_error(InterfaceMalformedCause::InvalidDiscriminant {
                field: crate::InterfaceValidationField::SymbolReferenceShape,
                actual: 9,
            }))
        );
    }

    #[test]
    fn symbol_reference_strings_name_the_executable_template() {
        // A compiler-known reference whose one declaration key is the single byte 0xff.
        let result = decode_words(&[3, 1, 1, 1, 0xff], None, |decoder| {
            decoder.exact_symbol::<bray_symbols::FunctionSymbolId>()
        });

        assert!(
            matches!(
                result,
                Err(ExecutableTemplateDecodeError::Validation(
                    InterfaceValidationError::InvalidUtf8 {
                        context: InterfaceValidationContext::ExecutableTemplate,
                        ..
                    }
                ))
            ),
            "{result:?}"
        );
    }

    #[test]
    fn semantic_values_that_templates_never_carry_are_unsupported() {
        assert_eq!(
            decode_words(&[], None, |decoder| SemanticDecoder::<SymbolIds>::text(decoder)),
            Err(template_error(InterfaceMalformedCause::Unsupported {
                field: ExecutableTemplateField::TextValue.into(),
            }))
        );
    }

    #[test]
    fn target_mismatch_reports_both_compatibility_digests() {
        let target = bray_ir::MirTargetContract::new(
            bray_target::NativeTarget::X86_64LinuxGnu.profile(),
            bray_runtime_interface::RuntimeAbiVersion::new(1, 0),
        );

        let actual = [0; 32];

        assert_eq!(
            decode_with(
                &actual,
                &ProjectionSymbols(
                    bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(7)).into()
                ),
                &SemanticValueStore::try_new().expect("fixture semantic value store must be valid"),
                None,
                |decoder| decoder.require_target(&target),
            ),
            Err(ExecutableTemplateDecodeError::Validation(
                InterfaceValidationError::ExecutableTemplateTargetMismatch {
                    expected: target.compatibility_digest(),
                    actual,
                }
            ))
        );
    }

    #[test]
    fn block_records_report_the_exact_slot_conflict() {
        let block = |operation_slots: Vec<u32>| BlockRecord { parameter_slots: Vec::new(), operation_slots };

        assert_eq!(
            super::validate_block_record(&block(vec![3, 1])),
            Err(template_error(InterfaceMalformedCause::OrderingViolation {
                field: ExecutableTemplateField::BlockOperation.into(),
                previous: 3,
                actual: 1,
            }))
        );

        assert_eq!(
            super::operation_owners(&[block(vec![0]), block(vec![0])], vec![None]),
            Err(template_error(InterfaceMalformedCause::Duplicate {
                field: ExecutableTemplateField::BlockOperation.into(),
                index: 0,
            }))
        );

        assert_eq!(
            super::operation_owners(&[block(vec![4])], vec![None]),
            Err(template_error(InterfaceMalformedCause::InvalidReference {
                field: ExecutableTemplateField::BlockOperation.into(),
                index: 4,
                available: 1,
            }))
        );

        assert_eq!(
            super::operation_owners(&[block(vec![1])], vec![None, None]),
            Err(template_error(InterfaceMalformedCause::MissingAt {
                field: ExecutableTemplateField::OperationOwner.into(),
                index: 0,
            }))
        );
    }

    #[test]
    fn block_defined_values_must_be_listed_by_their_block() {
        let values = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

        let ty = values
            .intern_type(bray_symbols::TypeData::Error)
            .expect("fixture type must intern");

        let value = |origin| ValueRecord { ty, origin };

        // Value 1 claims block 0, but block 0 lists only value 0.
        assert_eq!(
            super::validate_block_parameters(
                &[BlockRecord {
                    parameter_slots: vec![0],
                    operation_slots: Vec::new()
                }],
                &[
                    value(ValueRecordOrigin::Block(0)),
                    value(ValueRecordOrigin::Block(0))
                ],
                vec![false, false],
            ),
            Err(template_error(InterfaceMalformedCause::MissingAt {
                field: ExecutableTemplateField::BlockParameter.into(),
                index: 1,
            }))
        );
    }

    /// Raw template fields for one unit whose operations each negate a unit immediate of type 0.
    #[derive(Clone)]
    struct Payload {
        entry: u32,
        /// Block kind tag, parameter value slots and operation slots.
        blocks: Vec<(u32, Vec<u32>, Vec<u32>)>,
        /// Value origin tag and slot.
        values: Vec<(u32, u32)>,
        /// Result value slot of each operation.
        operations: Vec<Option<u32>>,
        frame: Option<FramePayload>,
        /// Block that ends in each entry check.
        entry_checks: Vec<u32>,
    }

    /// A frame descriptor whose states each enter and broadcast to the block of the same slot.
    #[derive(Clone)]
    struct FramePayload {
        completion: Option<u32>,
        capture: Option<(u32, u32)>,
        /// State identity and entry block slot.
        states: Vec<(u32, u32)>,
    }

    impl Payload {
        /// One ordinary block that owns one operation defining value 0.
        fn valid() -> Self {
            Self {
                entry: 0,
                blocks: vec![(0, Vec::new(), vec![0])],
                values: vec![(1, 0)],
                operations: vec![Some(0)],
                frame: None,
                entry_checks: Vec::new(),
            }
        }

        fn encode(&self, target: &bray_ir::MirTargetContract) -> Vec<u8> {
            let frame_id = [7; 32];
            let mut wire = WireEncoder::new();

            wire.write_u32(super::FORMAT_VERSION);

            // Each reference table is empty because the template is decoded without a selected graph.
            for _ in 0..crate::implementation::executable::support::TemplateTable::COUNT {
                wire.write_u32(0);
            }

            wire.write_bytes(&target.compatibility_digest());

            match self.frame {
                Some(_) => {
                    wire.write_u32(1);
                    wire.write_bytes(&frame_id);
                }
                None => wire.write_u32(0),
            }

            wire.write_u32(self.entry);
            wire.write_u32(slot_count(self.blocks.len()));

            for (kind, parameters, operations) in &self.blocks {
                wire.write_u32(*kind);

                for slots in [parameters, operations] {
                    wire.write_u32(slot_count(slots.len()));

                    for slot in slots {
                        wire.write_u32(*slot);
                    }
                }
            }

            wire.write_u32(0);
            wire.write_u32(slot_count(self.values.len()));

            for (origin, slot) in &self.values {
                wire.write_u32(0);
                wire.write_u32(*origin);
                wire.write_u32(*slot);
            }

            wire.write_u32(slot_count(self.operations.len()));

            for result in &self.operations {
                match result {
                    Some(slot) => {
                        wire.write_u32(1);
                        wire.write_u32(*slot);
                    }
                    None => wire.write_u32(0),
                }

                // Unary negation of an immediate unit operand of type 0.
                for word in [3, 0, 2, 2, 0] {
                    wire.write_u32(word);
                }
            }

            // Every block ends in `Unreachable`.
            for _ in &self.blocks {
                wire.write_u32(6);
            }

            match &self.frame {
                Some(frame) => {
                    wire.write_u32(1);
                    wire.write_bytes(&frame_id);

                    // The runtime ABI version and the five frame operation versions are all 1.0.
                    for _ in 0..6 {
                        wire.write_u16(1);
                        wire.write_u16(0);
                    }

                    // The result type 0, which is not a wrapped optional result.
                    wire.write_u32(0);
                    wire.write_u32(0);

                    for state in frame.completion.iter().map(|state| [*state]) {
                        wire.write_u32(1);
                        wire.write_u32(state[0]);
                    }

                    if frame.completion.is_none() {
                        wire.write_u32(0);
                    }

                    match frame.capture {
                        Some((quiescence, destruction)) => {
                            wire.write_u32(1);
                            wire.write_u32(quiescence);
                            wire.write_u32(destruction);
                        }
                        None => wire.write_u32(0),
                    }

                    wire.write_u32(slot_count(frame.states.len()));

                    for (state, entry) in &frame.states {
                        wire.write_u32(*state);
                        wire.write_u32(*entry);

                        // Retention: broadcast block, no completion cleanup, no lanes.
                        for word in [*entry, 0, 0, 0, 0] {
                            wire.write_u32(word);
                        }
                    }
                }
                None => wire.write_u32(0),
            }

            // No cleanup continuation.
            wire.write_u32(0);

            wire.write_u32(slot_count(self.entry_checks.len()));

            for block in &self.entry_checks {
                wire.write_u32(*block);
            }

            wire.into_bytes()
        }

        fn decode(&self) -> Result<bray_ir::MirUnit, ExecutableTemplateDecodeError> {
            let target = bray_ir::MirTargetContract::new(
                bray_target::NativeTarget::X86_64LinuxGnu.profile(),
                bray_runtime_interface::RuntimeAbiVersion::new(1, 0),
            );

            let values = SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

            let symbols = ProjectionSymbols(
                bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(7)).into(),
            );

            let semantics = crate::InterfaceSemantics::new()
                .with_values([bray_symbols::TypeData::Error], [], [])
                .intern(&values, &symbols)
                .expect("fixture semantics must intern");

            let template = crate::InterfaceExecutableTemplate::new(
                bray_symbols::InterfaceSymbolId::new(0),
                bray_ir::MirExecutableTemplateId::ROOT,
                1,
                self.encode(&target),
            )
            .expect("fixture template must be valid");

            super::decode_executable_template(
                &template,
                symbols.0,
                bray_ir::MirUnitId::new(1),
                target,
                &semantics,
                None,
                &symbols,
                crate::InterfaceValidationLimits::default(),
            )
        }

        fn with(mut self, change: impl FnOnce(&mut Self)) -> Self {
            change(&mut self);

            self
        }
    }

    fn slot_count(count: usize) -> u32 {
        u32::try_from(count).expect("fixture counts fit u32")
    }

    #[test]
    fn fixture_payload_decodes_to_a_valid_unit() {
        // Each rejection below changes one part of this payload.
        let unit = Payload::valid().decode().expect("fixture payload must decode");

        assert_eq!(unit.validate(), Ok(()));
    }

    #[test]
    fn entry_block_must_be_ordinary() {
        let cases = [
            (1, ExecutableTemplateField::CleanupEntryBlock),
            (2, ExecutableTemplateField::LifecycleEntryBlock),
        ];

        for (kind, field) in cases {
            let payload = Payload::valid().with(|payload| payload.blocks[0].0 = kind);

            assert_eq!(
                payload.decode().map(|_| ()),
                Err(template_error(InterfaceMalformedCause::Unsupported { field: field.into() }))
            );
        }
    }

    #[test]
    fn an_entry_check_must_be_the_branch_of_a_block() {
        let field = ExecutableTemplateField::EntryCheck.into();

        let cases = [
            (0, InterfaceMalformedCause::Unsupported { field }),
            (7, InterfaceMalformedCause::InvalidReference { field, index: 7, available: 1 }),
        ];

        for (block, cause) in cases {
            let payload = Payload::valid().with(|payload| payload.entry_checks = vec![block]);

            assert_eq!(payload.decode().map(|_| ()), Err(template_error(cause)));
        }
    }

    #[test]
    fn operation_results_and_operation_values_must_name_each_other() {
        let one_block = |operations: Vec<u32>| vec![(0, Vec::new(), operations)];

        let cases = [
            (
                Payload::valid().with(|payload| payload.values = vec![(1, 5)]),
                InterfaceMalformedCause::InvalidReference {
                    field: ExecutableTemplateField::ValueOrigin.into(),
                    index: 5,
                    available: 1,
                },
            ),
            (
                Payload::valid().with(|payload| {
                    payload.blocks = one_block(vec![0, 1]);
                    payload.values = vec![(1, 1), (1, 0)];
                    payload.operations = vec![Some(1), Some(0)];
                }),
                InterfaceMalformedCause::OrderingViolation {
                    field: ExecutableTemplateField::ValueOrigin.into(),
                    previous: 1,
                    actual: 0,
                },
            ),
            (
                Payload::valid().with(|payload| payload.operations = vec![Some(3)]),
                InterfaceMalformedCause::ValueMismatch {
                    field: ExecutableTemplateField::OperationResult.into(),
                    expected: 0,
                    actual: 3,
                },
            ),
            (
                Payload::valid().with(|payload| payload.operations = vec![None]),
                InterfaceMalformedCause::MissingAt {
                    field: ExecutableTemplateField::OperationResult.into(),
                    index: 0,
                },
            ),
            (
                Payload::valid().with(|payload| {
                    payload.values = Vec::new();
                    payload.operations = vec![Some(4)];
                }),
                InterfaceMalformedCause::InvalidReference {
                    field: ExecutableTemplateField::OperationResult.into(),
                    index: 4,
                    available: 0,
                },
            ),
            (
                Payload::valid().with(|payload| {
                    payload.blocks = one_block(vec![0, 1]);
                    payload.operations = vec![Some(0), Some(0)];
                }),
                InterfaceMalformedCause::ValueMismatch {
                    field: ExecutableTemplateField::ValueOrigin.into(),
                    expected: 1,
                    actual: 0,
                },
            ),
            (
                Payload::valid().with(|payload| payload.blocks = vec![(0, vec![0], vec![0])]),
                InterfaceMalformedCause::ExecutableTemplateRule {
                    rule: bray_diagnostics::DiagnosticExecutableTemplateRule::BlockParameterFromOperation,
                    subject: Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::Value(0)),
                },
            ),
            (
                Payload::valid().with(|payload| {
                    payload.blocks = vec![(0, vec![0], vec![0])];
                    payload.values = vec![(0, 0)];
                }),
                InterfaceMalformedCause::ExecutableTemplateRule {
                    rule: bray_diagnostics::DiagnosticExecutableTemplateRule::OperationResultFromBlock,
                    subject: Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::Operation(0)),
                },
            ),
        ];

        for (payload, cause) in cases {
            assert_eq!(payload.decode().map(|_| ()), Err(template_error(cause)));
        }
    }

    #[test]
    fn frame_states_must_be_numbered_distinct_and_cover_their_references() {
        let frame = |completion, capture, states| {
            Payload::valid().with(|payload| {
                payload.blocks = vec![(0, Vec::new(), vec![0]), (0, Vec::new(), Vec::new())];
                payload.frame = Some(FramePayload { completion, capture, states });
            })
        };

        let cases = [
            (
                frame(None, None, Vec::new()),
                InterfaceMalformedCause::Missing { field: ExecutableTemplateField::FrameState.into() },
            ),
            (
                frame(None, None, vec![(1, 0)]),
                InterfaceMalformedCause::ValueMismatch {
                    field: ExecutableTemplateField::FrameState.into(),
                    expected: 0,
                    actual: 1,
                },
            ),
            (
                frame(None, None, vec![(0, 1), (1, 1)]),
                InterfaceMalformedCause::Duplicate {
                    field: ExecutableTemplateField::FrameStateEntry.into(),
                    index: 1,
                },
            ),
            (
                frame(Some(2), None, vec![(0, 0)]),
                InterfaceMalformedCause::InvalidReference {
                    field: ExecutableTemplateField::FrameCompletionState.into(),
                    index: 2,
                    available: 1,
                },
            ),
            (
                frame(None, Some((0, 3)), vec![(0, 0), (1, 1)]),
                InterfaceMalformedCause::InvalidReference {
                    field: ExecutableTemplateField::FrameCaptureCleanup.into(),
                    index: 3,
                    available: 2,
                },
            ),
            (
                frame(None, Some((1, 1)), vec![(0, 0), (1, 1)]),
                InterfaceMalformedCause::Duplicate {
                    field: ExecutableTemplateField::FrameCaptureCleanup.into(),
                    index: 1,
                },
            ),
        ];

        for (payload, cause) in cases {
            assert_eq!(payload.decode().map(|_| ()), Err(template_error(cause)));
        }
    }

    #[test]
    fn decoded_bodies_report_the_broken_unit_rule() {
        use bray_diagnostics::{
            DiagnosticInterfaceMalformedCause as Cause, DiagnosticInterfaceValidationContext,
            DiagnosticInterfaceValidationFailure, DiagnosticMirValidationRule as Rule,
            DiagnosticMirValidationSite as Site, DiagnosticMirValidationSubject as Subject,
        };

        let cases = [
            (
                Payload::valid().with(|payload| {
                    payload.values = Vec::new();
                    payload.operations = vec![None];
                }),
                Cause::UnitRule {
                    rule: Rule::OperationResultMissing,
                    site: Site::Operation(0),
                    subject: None,
                },
            ),
            (
                Payload::valid().with(|payload| {
                    payload.blocks = vec![(0, Vec::new(), vec![0]), (0, Vec::new(), Vec::new())];

                    payload.frame = Some(FramePayload {
                        completion: Some(0),
                        capture: None,
                        states: vec![(0, 0)],
                    });
                }),
                Cause::UnitRule {
                    rule: Rule::CompletionStateWithoutStorage,
                    site: Site::Unit,
                    subject: Some(Subject::FrameState(0)),
                },
            ),
        ];

        for (payload, cause) in cases {
            let Err(ExecutableTemplateDecodeError::Validation(error)) = payload.decode() else {
                panic!("a broken unit rule must fail validation");
            };

            assert_eq!(
                error.into_diagnostic_failure(),
                DiagnosticInterfaceValidationFailure::Malformed {
                    context: DiagnosticInterfaceValidationContext::ExecutableTemplate,
                    cause,
                }
            );
        }
    }

    #[test]
    fn a_broken_unit_rule_renders_its_rule_and_location() {
        let payload = Payload::valid().with(|payload| {
            payload.values = Vec::new();
            payload.operations = vec![None];
        });

        let Err(ExecutableTemplateDecodeError::Validation(error)) = payload.decode() else {
            panic!("a result-less value operation must fail validation");
        };

        let diagnostic = error.into_diagnostic();

        assert_eq!(
            bray_messages::DiagnosticRenderer::english().render(&diagnostic).message(),
            "executable template has an operation that produces a value but declares no result, at operation 0"
        );
    }

    #[test]
    fn frame_descriptor_for_another_protected_frame_is_rejected_before_the_builder() {
        let unit_frame = bray_runtime_interface::ProtectedAsyncFrameId::new([1; 32]);
        let other_frame = bray_runtime_interface::ProtectedAsyncFrameId::new([2; 32]);
        let abi = bray_runtime_interface::RuntimeAbiVersion::new(1, 0);
        let kind = bray_ir::MirUnitKind::ProtectedAsyncFrame(unit_frame);

        assert_eq!(super::validate_frame_descriptor(&kind, unit_frame, abi, abi), Ok(()));

        assert_eq!(
            super::validate_frame_descriptor(&kind, other_frame, abi, abi),
            Err(super::super::super::support::broken_rule(
                bray_diagnostics::DiagnosticExecutableTemplateRule::FrameDescriptorOtherFrame,
                None,
            ))
        );
    }

    #[test]
    fn panic_location_in_a_generated_source_is_rejected() {
        let mut wire = WireEncoder::new();

        wire.write_u32(1);
        wire.write_bytes(&[0; 32]);
        wire.write_u32(1 << 31);
        wire.write_u32(0);
        wire.write_u32(0);
        wire.write_u64(0);

        assert_eq!(
            super::read_panic_source(&mut WireReader::new(wire.bytes())),
            Err(super::super::super::support::broken_rule(
                bray_diagnostics::DiagnosticExecutableTemplateRule::PanicSourceGenerated,
                None,
            ))
        );
    }
}
