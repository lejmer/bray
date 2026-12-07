use bray_ir::{
    MirBlockId, MirBlockKind, MirExecutableTemplateId, MirImportedExecutableKey, MirOperationKind, MirSourceAnchor,
    MirStorageKind, MirTargetContract, MirUnit, MirUnitBuilder, MirUnitId, MirUnitKind,
};
use bray_source::{SourceId, SourceSpan, SourceVersion, TextRange, TextSize};
use bray_symbols::AnySymbolId;

use crate::implementation::map_wire_error;
use crate::semantic::SemanticDecodeContext;
use crate::wire::WireReader;
use crate::{
    ImportedSemantics, InterfaceExecutableTemplate, InterfaceSymbolResolver, InterfaceValidationError,
    InterfaceValidationLimits,
};

use super::super::support::{
    ExecutableTemplateReferences, ExecutableTemplateSlots, FORMAT_VERSION, read_count, read_optional, read_u32,
};

/// Failure while reconstructing one imported executable template.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutableTemplateDecodeError {
    /// The encoded template is malformed or references absent interface semantics.
    Malformed,
    /// The encoded template was lowered for a different target contract.
    TargetMismatch,
    /// The encoded template violated package-interface validation policy.
    Validation(InterfaceValidationError),
}

/// Reads the interface slots that one executable template references.
pub fn executable_template_references(
    template: &InterfaceExecutableTemplate,
    limits: InterfaceValidationLimits,
) -> Result<ExecutableTemplateReferences, ExecutableTemplateDecodeError> {
    let mut reader = WireReader::new(template.payload());

    if read_u32(&mut reader)? != FORMAT_VERSION {
        return Err(ExecutableTemplateDecodeError::Malformed);
    }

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
        semantic: SemanticDecodeContext::new(limits),
        semantics,
        slots,
        symbols,
        unit,
        owner,
        identity: template.identity(),
        family_size: template.family_size(),
        target: target.profile().identity().clone(),
    };

    if read_u32(&mut decoder.reader)? != FORMAT_VERSION {
        return Err(ExecutableTemplateDecodeError::Malformed);
    }

    ExecutableTemplateReferences::read(&mut decoder.reader, limits)?;

    decoder.require_target(&target)?;

    let kind = decoder.unit_kind()?;
    let entry_slot = read_u32(&mut decoder.reader)?;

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

    let block_count = decoder.count()?;
    let mut block_records = decoder.items(block_count)?;
    let mut blocks = decoder.derived_items(block_count)?;

    decoder.charge_items::<bray_ir::MirBlock>(block_count)?;

    for _ in 0..block_count {
        let kind = decoder.block_kind()?;
        let parameter_slots = decoder.slots()?;
        let operation_slots = decoder.slots()?;

        let block = builder
            .push_block(source.clone(), kind)
            .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        blocks.push(block);

        block_records.push(BlockRecord { parameter_slots, operation_slots });
    }

    let storage_count = decoder.count()?;
    let mut storages = decoder.items(storage_count)?;

    decoder.charge_items::<bray_ir::MirStorage>(storage_count)?;

    for _ in 0..storage_count {
        let kind = decoder.storage_kind()?;
        let ty = decoder.ty()?;

        let storage = builder
            .push_storage(source.clone(), kind, ty)
            .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        storages.push(storage);
    }

    let value_count = decoder.count()?;
    let mut values = decoder.items(value_count)?;

    decoder.charge_items::<bray_ir::MirValue>(value_count)?;

    for _ in 0..value_count {
        let ty = decoder.ty()?;

        let origin = match read_u32(&mut decoder.reader)? {
            0 => ValueRecordOrigin::Block(read_u32(&mut decoder.reader)?),
            1 => ValueRecordOrigin::Operation(read_u32(&mut decoder.reader)?),
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        values.push(ValueRecord { ty, origin });
    }

    let operation_count = decoder.count()?;
    let mut operations = decoder.items(operation_count)?;

    decoder.charge_items::<bray_ir::MirOperation>(operation_count)?;

    for _ in 0..operation_count {
        let result = read_optional(&mut decoder.reader, read_u32)?;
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

    let mut seen_parameters = decoder.derived_items(values.len())?;

    seen_parameters.resize(values.len(), false);

    let mut operation_owner_slots = decoder.derived_items(operation_count)?;

    operation_owner_slots.resize(operation_count, None);

    decoder.reader.finish().map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

    validate_block_parameters(&block_records, &values, seen_parameters)?;

    let operation_owners = operation_owners(&block_records, operation_owner_slots)?;

    push_values_and_operations(&mut builder, &source, &blocks, &operation_owners, &operations, &values)?;

    for ((block, terminator), record) in blocks.iter().copied().zip(terminators).zip(&block_records) {
        validate_block_record(record)?;

        builder.set_terminator(block, source.clone(), terminator);
    }

    if let Some(frame) = frame {
        if !matches!(&kind, MirUnitKind::ProtectedAsyncFrame(expected) if *expected == frame.frame())
            || frame.abi_version() != target_abi
        {
            return Err(ExecutableTemplateDecodeError::Malformed);
        }

        builder.set_frame_descriptor(frame);
    }

    if let Some(continuation) = cleanup_continuation {
        builder.set_cleanup_continuation(continuation);
    }

    let entry = item(&blocks, entry_slot)?;

    let unit = builder.finish(entry);

    if !unit.is_valid() {
        return Err(ExecutableTemplateDecodeError::Malformed);
    }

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
    source: Option<([u8; 32], SourceSpan, SourceVersion)>,
}

fn read_panic_source(
    reader: &mut WireReader<'_>,
) -> Result<Option<([u8; 32], SourceSpan, SourceVersion)>, ExecutableTemplateDecodeError> {
    let raw = read_optional(reader, |reader| {
        Ok((
            reader.read_array::<32>().map_err(map_wire_error)?,
            read_u32(reader)?,
            read_u32(reader)?,
            read_u32(reader)?,
            reader.read_u64().map_err(map_wire_error)?,
        ))
    })?;

    raw.map(|(namespace, source, start, end, version)| {
        let source = SourceId::stored(source).ok_or(ExecutableTemplateDecodeError::Malformed)?;
        let start = TextSize::new(start);
        let end = TextSize::new(end);

        if start > end {
            return Err(ExecutableTemplateDecodeError::Malformed);
        }

        Ok((
            namespace,
            SourceSpan::new(source, TextRange::new(start, end)),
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
    pub(super) family_size: u32,
    target: bray_target::TargetIdentity,
}

fn operation_owners(
    blocks: &[BlockRecord],
    mut owners: Vec<Option<u32>>,
) -> Result<Vec<u32>, ExecutableTemplateDecodeError> {
    for (block, record) in blocks.iter().enumerate() {
        let block = u32::try_from(block).map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        for operation in &record.operation_slots {
            let owner = owners
                .get_mut(index(*operation)?)
                .ok_or(ExecutableTemplateDecodeError::Malformed)?;

            if owner.replace(block).is_some() {
                return Err(ExecutableTemplateDecodeError::Malformed);
            }
        }
    }

    owners
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or(ExecutableTemplateDecodeError::Malformed)
}

fn validate_block_parameters(
    blocks: &[BlockRecord],
    values: &[ValueRecord],
    mut seen: Vec<bool>,
) -> Result<(), ExecutableTemplateDecodeError> {
    for (block, record) in blocks.iter().enumerate() {
        let block = u32::try_from(block).map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        for parameter in &record.parameter_slots {
            let parameter = index(*parameter)?;

            let value = values.get(parameter).ok_or(ExecutableTemplateDecodeError::Malformed)?;

            if seen.get(parameter).copied() != Some(false)
                || !matches!(value.origin, ValueRecordOrigin::Block(owner) if owner == block)
            {
                return Err(ExecutableTemplateDecodeError::Malformed);
            }

            seen[parameter] = true;
        }
    }

    if values
        .iter()
        .zip(seen)
        .any(|(value, seen)| matches!(value.origin, ValueRecordOrigin::Block(_)) != seen)
    {
        return Err(ExecutableTemplateDecodeError::Malformed);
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

    for (value_slot, value) in values.iter().enumerate() {
        match value.origin {
            ValueRecordOrigin::Block(block_slot) => {
                let block = item(blocks, block_slot)?;

                let id = builder
                    .push_block_parameter(block, source.clone(), value.ty)
                    .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

                require_slot(id.slot(), value_slot)?;
            }
            ValueRecordOrigin::Operation(operation_slot) => {
                let operation_index = index(operation_slot)?;

                while next_operation < operation_index {
                    push_operation(
                        builder,
                        source.clone(),
                        blocks,
                        operation_owners,
                        operations,
                        next_operation,
                        None,
                    )?;

                    next_operation += 1;
                }

                if operation_index != next_operation
                    || operations.get(operation_index).and_then(|operation| operation.result)
                        != Some(u32::try_from(value_slot).map_err(|_| ExecutableTemplateDecodeError::Malformed)?)
                {
                    return Err(ExecutableTemplateDecodeError::Malformed);
                }

                let commit = push_operation(
                    builder,
                    source.clone(),
                    blocks,
                    operation_owners,
                    operations,
                    next_operation,
                    Some(value.ty),
                )?;

                require_slot(
                    commit.result().ok_or(ExecutableTemplateDecodeError::Malformed)?.slot(),
                    value_slot,
                )?;

                next_operation += 1;
            }
        }
    }

    while next_operation < operations.len() {
        push_operation(
            builder,
            source.clone(),
            blocks,
            operation_owners,
            operations,
            next_operation,
            None,
        )?;

        next_operation += 1;
    }

    Ok(())
}

fn push_operation(
    builder: &mut MirUnitBuilder,
    source: MirSourceAnchor,
    blocks: &[MirBlockId],
    owners: &[u32],
    operations: &[OperationRecord],
    operation: usize,
    result_type: Option<bray_symbols::TypeId>,
) -> Result<bray_ir::MirOperationCommit, ExecutableTemplateDecodeError> {
    let record = operations.get(operation).ok_or(ExecutableTemplateDecodeError::Malformed)?;

    if record.result.is_some() != result_type.is_some() {
        return Err(ExecutableTemplateDecodeError::Malformed);
    }

    let owner = item(blocks, *owners.get(operation).ok_or(ExecutableTemplateDecodeError::Malformed)?)?;

    let source = match record.source {
        Some((namespace, span, version)) => {
            let MirSourceAnchor::ImportedExecutable(key) = source else {
                panic!("imported operation must use its imported executable source");
            };

            MirSourceAnchor::imported_source(key, namespace, span, version)
        }
        None => source,
    };

    let commit = builder
        .push_operation(owner, source, record.kind.clone(), result_type)
        .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

    require_slot(commit.operation().slot(), operation)?;

    Ok(commit)
}

fn validate_block_record(record: &BlockRecord) -> Result<(), ExecutableTemplateDecodeError> {
    if !record.parameter_slots.windows(2).all(|pair| pair[0] < pair[1])
        || !record.operation_slots.windows(2).all(|pair| pair[0] < pair[1])
    {
        return Err(ExecutableTemplateDecodeError::Malformed);
    }

    Ok(())
}

pub(super) fn index(slot: u32) -> Result<usize, ExecutableTemplateDecodeError> {
    usize::try_from(slot).map_err(|_| ExecutableTemplateDecodeError::Malformed)
}

fn item<T: Copy>(items: &[T], slot: u32) -> Result<T, ExecutableTemplateDecodeError> {
    items.get(index(slot)?).copied().ok_or(ExecutableTemplateDecodeError::Malformed)
}

fn require_slot(actual: u32, expected: usize) -> Result<(), ExecutableTemplateDecodeError> {
    if usize::try_from(actual).ok() == Some(expected) {
        Ok(())
    } else {
        Err(ExecutableTemplateDecodeError::Malformed)
    }
}

impl From<InterfaceValidationError> for ExecutableTemplateDecodeError {
    fn from(error: InterfaceValidationError) -> Self {
        Self::Validation(error)
    }
}

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn count(&mut self) -> Result<usize, InterfaceValidationError> {
        read_count(&mut self.reader, self.semantic.limits())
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
        let digest = self.reader.read_array::<32>().map_err(map_wire_error)?;

        if digest != target.compatibility_digest() {
            return Err(ExecutableTemplateDecodeError::TargetMismatch);
        }

        Ok(())
    }

    fn unit_kind(&mut self) -> Result<MirUnitKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirUnitKind::Synchronous),
            1 => Ok(MirUnitKind::ProtectedAsyncFrame(self.frame_id()?)),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn block_kind(&mut self) -> Result<MirBlockKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirBlockKind::Ordinary),
            1 => Ok(MirBlockKind::CleanupBroadcast),
            2 => Ok(MirBlockKind::LifecycleResolution),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn storage_kind(&mut self) -> Result<MirStorageKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirStorageKind::Parameter(read_u32(&mut self.reader)?)),
            10 => Ok(MirStorageKind::BorrowedParameter(read_u32(&mut self.reader)?)),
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
                let witness_count = self.count()?;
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
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::SemanticValueStore;

    use super::ExecutableTemplateDecodeError;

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
        fn dependency_contract_id(
            &mut self,
            _: bray_symbols::DependencyContractTemplateId,
        ) -> Result<crate::InterfaceDependencyContractId, ()> {
            Ok(crate::InterfaceDependencyContractId::new(0))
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

        decode_with(bytes, symbols, &values, |decoder| decoder.projection_kind())
    }

    /// Decodes one value beside an interface whose only record is an empty dependency contract.
    fn decode_with<T>(
        bytes: &[u8],
        symbols: &ProjectionSymbols,
        values: &SemanticValueStore,
        decode: impl FnOnce(&mut super::Decoder<'_, '_, ProjectionSymbols>) -> Result<T, ExecutableTemplateDecodeError>,
    ) -> Result<T, ExecutableTemplateDecodeError> {
        let semantics = crate::InterfaceSemantics::new()
            .with_values([crate::InterfaceDependencyContract::new([])], [], [], [])
            .intern(values, symbols)
            .expect("fixture `intern` call must succeed");

        decode(&mut super::Decoder {
            reader: crate::wire::WireReader::new(bytes),
            semantic: crate::semantic::SemanticDecodeContext::new(crate::InterfaceValidationLimits::default()),
            semantics: &semantics,
            slots: None,
            symbols,
            unit: bray_ir::MirUnitId::new(1),
            owner: symbols.0,
            identity: bray_ir::MirExecutableTemplateId::new(0),
            family_size: 1,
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

        let dependency = values
            .empty_dependency_contract_template()
            .expect("fixture contract must intern");

        let behavior = CallablePhaseBehavior::empty(dependency)
            .with_may_unwind(false)
            .with_execution_properties([ExecutionProperty::Total]);

        let entry = PredicateSemanticSummary::new(dependency);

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
            decode_with(&bytes, &symbols, &values, |decoder| decoder.phase_behaviors()),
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
                Err(ExecutableTemplateDecodeError::Malformed)
            );
        }
    }
}
