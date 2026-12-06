// rust-style: allow(module-too-large, reason = "the executable MIR wire decoder keeps one exhaustive operation and terminator mapping")

use bray_symbols::DefaultValueProvider;
use std::collections::BTreeSet;
use std::sync::Arc;

use bray_bound_tree::{
    BoundCallResult, BoundFutureConstruction, CheckedMemoryOperationKind, ConstructionInputId,
    ConstructionTarget, ConversionTarget, InlineAssemblyContract, InlineAssemblyOperand,
    InlineAssemblyOperandKind, MAX_INLINE_ASSEMBLY_OPERANDS, MemoryOrder, PatternOperation,
    PatternProjection, SelectedConversion, SelectedImplementationWitness,
};
use bray_ir::{
    MirAggregate, MirAggregateKind, MirAnonymousCallableReference, MirBinaryOperator, MirBlockId,
    MirBlockKind, MirCall, MirCallArgument, MirCallTarget, MirCallableReference, MirCleanupEdge,
    MirCleanupPhase, MirConstruction, MirConstructionInput, MirEdge, MirExecutableTemplateId,
    MirFrameDescriptor, MirFrameReference, MirFrameState, MirImmediateValue,
    MirImportedExecutableKey, MirMemoryOperation, MirNumericConversionKind, MirOperand,
    MirOperationKind, MirPanicCause, MirPatternPredicate, MirPlace, MirProjection,
    MirProjectionKind, MirRuntimeReference, MirSourceAnchor, MirStorageId, MirStorageKind,
    MirStoreKind, MirSwitchCase, MirTargetContract, MirTerminatorKind, MirTextOperation,
    MirTextOperationKind, MirUnaryOperator, MirUnit, MirUnitBuilder, MirUnitId, MirUnitKind,
    MirValueId,
};
use bray_runtime_interface::{
    ExecutionLaneRequirement, ProtectedAsyncFrameId, ProtectedFrameAbiOperation,
    ProtectedFrameAbiVersions, RuntimeAbiRole, RuntimeAbiVersion,
};
use bray_source::{SourceId, SourceSpan, SourceVersion, TextRange, TextSize};
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, CallableInstanceData, CallableInstanceId,
    CallablePhaseBehaviors, ConstantTermId, DependencyContractTemplateId, ExactSymbolId,
    GenericOwnerId, GenericSubstitutionId, ImplementationInstanceId, ImplementationRequirementKey,
    SemanticDecoder, SemanticSymbol, SemanticValue, StaticReferenceId, SymbolIds, SymbolOrdinal,
    TraitApplicationId, TraitConstraintDispatch, TypeId,
};

use crate::implementation::map_wire_error;
use crate::semantic::{SemanticDecodeContext, read_symbol_reference};
use crate::wire::WireReader;
use crate::{
    ImportedSemantics, InterfaceConstantValueKind, InterfaceExecutableTemplate,
    InterfaceSymbolResolver, InterfaceValidationError, InterfaceValidationLimits,
};
use bray_target::InlineAssemblyOptions;

use super::support::{
    ExecutableTemplateReferences, ExecutableTemplateSlots, FORMAT_VERSION, TemplateTable,
    read_bool, read_count, read_optional, read_u32,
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
#[expect(
    clippy::too_many_arguments,
    reason = "decoding binds one payload to its exact semantic graph and consumer"
)]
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

    let key = MirImportedExecutableKey::new(owner, template.identity())
        .with_platform_service(template.platform_service());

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

        block_records.push(BlockRecord {
            parameter_slots,
            operation_slots,
        });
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

        operations.push(OperationRecord {
            result,
            kind,
            source,
        });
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

    decoder
        .reader
        .finish()
        .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

    validate_block_parameters(&block_records, &values, seen_parameters)?;

    let operation_owners = operation_owners(&block_records, operation_owner_slots)?;

    push_values_and_operations(
        &mut builder,
        &source,
        &blocks,
        &operation_owners,
        &operations,
        &values,
    )?;

    for ((block, terminator), record) in blocks.iter().copied().zip(terminators).zip(&block_records)
    {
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

#[derive(Clone, Copy)]
enum AssemblyConstantRole {
    Text,
    Integer,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum AssemblyConstantPayload {
    Text(std::sync::Arc<str>),
    Integer(u64),
}

fn assembly_constant_payload(
    role: AssemblyConstantRole,
    kind: &InterfaceConstantValueKind,
) -> Option<AssemblyConstantPayload> {
    match (role, kind) {
        (AssemblyConstantRole::Text, InterfaceConstantValueKind::String(text)) => {
            Some(AssemblyConstantPayload::Text(text.clone()))
        }
        (AssemblyConstantRole::Integer, InterfaceConstantValueKind::Integer(integer)) => {
            integer.to_u64().map(AssemblyConstantPayload::Integer)
        }
        _ => None,
    }
}

fn assembly_options_valid(bits: u64, has_normal_output: bool) -> bool {
    InlineAssemblyOptions::try_new(bits)
        .is_some_and(|options| !options.may_unwind() && (has_normal_output || !options.pure()))
}

fn assembly_type_counts(contract: InlineAssemblyContract) -> (usize, usize, usize) {
    let mut inputs = 0_usize;
    let mut outputs = 0_usize;
    let mut labels = 0_usize;

    for operand in contract.operands() {
        inputs += usize::from(operand.runtime_input().is_some());
        outputs += usize::from(operand.output().is_some());
        labels += usize::from(operand.kind() == InlineAssemblyOperandKind::Label);
    }

    (inputs, outputs, labels)
}

struct Decoder<'data, 'semantics, R> {
    reader: WireReader<'data>,
    semantic: SemanticDecodeContext,
    semantics: &'semantics ImportedSemantics,
    // A selected graph renumbers the interface slots that the template encodes.
    slots: Option<&'semantics ExecutableTemplateSlots>,
    symbols: &'semantics R,
    unit: MirUnitId,
    owner: AnySymbolId,
    identity: MirExecutableTemplateId,
    family_size: u32,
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

            let value = values
                .get(parameter)
                .ok_or(ExecutableTemplateDecodeError::Malformed)?;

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
                    || operations
                        .get(operation_index)
                        .and_then(|operation| operation.result)
                        != Some(
                            u32::try_from(value_slot)
                                .map_err(|_| ExecutableTemplateDecodeError::Malformed)?,
                        )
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
                    commit
                        .result()
                        .ok_or(ExecutableTemplateDecodeError::Malformed)?
                        .slot(),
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
    let record = operations
        .get(operation)
        .ok_or(ExecutableTemplateDecodeError::Malformed)?;

    if record.result.is_some() != result_type.is_some() {
        return Err(ExecutableTemplateDecodeError::Malformed);
    }

    let owner = item(
        blocks,
        *owners
            .get(operation)
            .ok_or(ExecutableTemplateDecodeError::Malformed)?,
    )?;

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
    if !record
        .parameter_slots
        .windows(2)
        .all(|pair| pair[0] < pair[1])
        || !record
            .operation_slots
            .windows(2)
            .all(|pair| pair[0] < pair[1])
    {
        return Err(ExecutableTemplateDecodeError::Malformed);
    }

    Ok(())
}

fn index(slot: u32) -> Result<usize, ExecutableTemplateDecodeError> {
    usize::try_from(slot).map_err(|_| ExecutableTemplateDecodeError::Malformed)
}

fn item<T: Copy>(items: &[T], slot: u32) -> Result<T, ExecutableTemplateDecodeError> {
    items
        .get(index(slot)?)
        .copied()
        .ok_or(ExecutableTemplateDecodeError::Malformed)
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

/// Reads semantic values written through the executable template encoder.
impl<R: InterfaceSymbolResolver> SemanticDecoder<SymbolIds> for Decoder<'_, '_, R> {
    type Error = ExecutableTemplateDecodeError;

    fn variant(&mut self) -> Result<u32, Self::Error> {
        self.word()
    }

    fn unknown_variant(&mut self, _tag: u32) -> Self::Error {
        self.invalid()
    }

    fn word(&mut self) -> Result<u32, Self::Error> {
        Ok(read_u32(&mut self.reader)?)
    }

    fn sequence<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, Self::Error>,
    ) -> Result<Vec<T>, Self::Error> {
        let count = self.count()?;
        let mut items = self.items(count)?;

        for _ in 0..count {
            items.push(item(self)?);
        }

        Ok(items)
    }

    fn text(&mut self) -> Result<Arc<str>, Self::Error> {
        Err(self.invalid())
    }

    fn bytes(&mut self) -> Result<Arc<[u8]>, Self::Error> {
        Err(self.invalid())
    }

    fn allocate(&mut self, bytes: usize) -> Result<(), Self::Error> {
        Ok(self.semantic.charge_items::<u8>(bytes)?)
    }

    fn invalid(&mut self) -> Self::Error {
        ExecutableTemplateDecodeError::Malformed
    }

    fn ty(&mut self) -> Result<TypeId, Self::Error> {
        self.ty()
    }

    fn constant_value(&mut self) -> Result<bray_symbols::ConstantValueId, Self::Error> {
        self.constant_value()
    }

    fn constant_term(&mut self) -> Result<ConstantTermId, Self::Error> {
        self.constant_term()
    }

    fn substitution(&mut self) -> Result<GenericSubstitutionId, Self::Error> {
        self.substitution()
    }

    fn trait_application(&mut self) -> Result<TraitApplicationId, Self::Error> {
        self.trait_application()
    }

    fn dependency_contract(&mut self) -> Result<DependencyContractTemplateId, Self::Error> {
        let slot = self.slot(TemplateTable::DependencyContract)?;

        self.semantics.dependency_contracts().get(slot).copied().ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn callable_instance(&mut self) -> Result<CallableInstanceId, Self::Error> {
        Err(self.invalid())
    }

    fn implementation_instance(&mut self) -> Result<ImplementationInstanceId, Self::Error> {
        self.implementation()
    }

    fn implementation_requirement(&mut self) -> Result<ImplementationRequirementKey, Self::Error> {
        self.implementation_requirement()
    }

    fn symbol<S: SemanticSymbol>(&mut self) -> Result<S, Self::Error> {
        S::try_from_symbol(self.symbol()?).ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn static_reference(&mut self) -> Result<StaticReferenceId, Self::Error> {
        Err(self.invalid())
    }
}

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    fn count(&mut self) -> Result<usize, InterfaceValidationError> {
        read_count(&mut self.reader, self.semantic.limits())
    }

    fn items<T>(&mut self, count: usize) -> Result<Vec<T>, ExecutableTemplateDecodeError> {
        self.semantic
            .allocate_items(&self.reader, count)
            .map_err(Into::into)
    }

    fn derived_items<T>(&mut self, count: usize) -> Result<Vec<T>, ExecutableTemplateDecodeError> {
        self.semantic
            .allocate_derived_items(count)
            .map_err(Into::into)
    }

    fn charge_items<T>(&mut self, count: usize) -> Result<(), ExecutableTemplateDecodeError> {
        self.semantic.charge_items::<T>(count).map_err(Into::into)
    }

    fn require_target(
        &mut self,
        target: &MirTargetContract,
    ) -> Result<(), ExecutableTemplateDecodeError> {
        let digest = self.reader.read_array::<32>().map_err(map_wire_error)?;

        if digest != target.compatibility_digest() {
            return Err(ExecutableTemplateDecodeError::TargetMismatch);
        }

        Ok(())
    }

    fn operation(&mut self) -> Result<MirOperationKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            22 => Ok(MirOperationKind::AdmitOutgoing {
                owner: self.outgoing_owner()?,
                runtime: self.runtime_reference()?,
            }),
            23 => Ok(MirOperationKind::DischargeOutgoing {
                owner: self.outgoing_owner()?,
                runtime: self.runtime_reference()?,
            }),
            32 => Ok(MirOperationKind::SuppressReport {
                report: self.place()?,
                incident: self.place()?,
                runtime: self.runtime_reference()?,
            }),
            1 => Ok(MirOperationKind::Store {
                kind: self.store_kind()?,
                destination: self.place()?,
                value: self.operand()?,
            }),
            29 => {
                let operand = self.operand()?;
                let count = self.count()?;
                let mut entries = self.items(count)?;

                for _ in 0..count {
                    entries.push(if read_bool(&mut self.reader)? {
                        let kind = read_u32(&mut self.reader)?;
                        let callable = self.callable_selection()?;

                        Some(match kind {
                            0 => bray_ir::MirTraitViewEntry::Callable(callable),
                            1 => bray_ir::MirTraitViewEntry::DefaultValue {
                                callable,
                                provider: self.exact_symbol()?,
                            },
                            _ => return Err(ExecutableTemplateDecodeError::Malformed),
                        })
                    } else {
                        None
                    });
                }

                Ok(MirOperationKind::TraitView {
                    operand,
                    entries: entries.into(),
                })
            }
            30 => Ok(MirOperationKind::TraitViewMethod {
                operand: self.operand()?,
                slot: bray_symbols::SymbolOrdinal::new(read_u32(&mut self.reader)?),
            }),
            2 => Ok(MirOperationKind::Borrow {
                kind: self.borrow_kind()?,
                place: self.place()?,
            }),
            3 => Ok(MirOperationKind::Unary {
                operator: self.unary_operator()?,
                operand: self.operand()?,
            }),
            4 => Ok(MirOperationKind::Binary {
                operator: self.binary_operator()?,
                left: self.operand()?,
                right: self.operand()?,
            }),
            5 => Ok(MirOperationKind::Aggregate(MirAggregate::new(
                self.aggregate_kind()?,
                self.operands()?,
            ))),
            6 => {
                let target = self.construction_target()?;
                let count = self.count()?;
                let mut inputs = self.items(count)?;

                for _ in 0..count {
                    inputs.push(self.construction_input()?);
                }

                Ok(MirOperationKind::Construct(MirConstruction::new(
                    target, inputs,
                )))
            }
            7 => Ok(MirOperationKind::Convert {
                operand: self.operand()?,
                conversion: self.conversion()?,
            }),
            8 => Ok(MirOperationKind::NumericConversion {
                kind: self.numeric_conversion_kind()?,
                operand: self.operand()?,
            }),
            9 => Ok(MirOperationKind::PatternProjection {
                subject: self.operand()?,
                projection: self.pattern_projection()?,
                operation: self.pattern_operation()?,
            }),
            11 => Ok(MirOperationKind::Call(self.call()?)),
            12 => Ok(MirOperationKind::Memory(Box::new(self.memory_operation()?))),
            13 => Ok(MirOperationKind::Text(self.text_operation()?)),
            14 => Ok(MirOperationKind::PanicReport(self.panic_cause()?)),
            28 => Ok(MirOperationKind::ReleaseBuffer {
                place: self.place()?,
                collection: self.cleanup_collection()?.map(Box::new),
            }),
            25 => Ok(MirOperationKind::Quiesce {
                place: self.place()?,
                collection: self.cleanup_collection()?.map(Box::new),
            }),
            16 => Ok(MirOperationKind::Destroy {
                place: self.place()?,
                abandoned: self.optional_operand()?,
                collection: self.cleanup_collection()?.map(Box::new),
            }),
            17 => Ok(MirOperationKind::Cleanup {
                phase: self.cleanup_phase()?,
                place: self.place()?,
                collection: self.cleanup_collection()?.map(Box::new),
            }),
            18 => Ok(MirOperationKind::Async(self.async_operation()?)),
            19 => Ok(MirOperationKind::DeclaredCallable(
                MirCallableReference::new(self.callable_instance()?, self.value()?),
            )),
            20 => {
                let identity = MirExecutableTemplateId::new(read_u32(&mut self.reader)?);

                if identity.raw() <= self.identity.raw() || identity.raw() >= self.family_size {
                    return Err(ExecutableTemplateDecodeError::Malformed);
                }

                Ok(MirOperationKind::AnonymousCallable(
                    MirAnonymousCallableReference::imported(MirImportedExecutableKey::new(
                        self.owner, identity,
                    )),
                ))
            }
            21 => {
                let kind = match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirNullableQueryKind::IsPresent,
                    1 => bray_ir::MirNullableQueryKind::IsAbsent,
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                let operand = self.operand()?;
                let operand_type = self.ty()?;
                let nullable_type = self.ty()?;
                let result_type = self.ty()?;

                validate_decoded_nullable_query_types(
                    operand_type,
                    nullable_type,
                    result_type,
                    self.semantics,
                )?;

                Ok(MirOperationKind::NullableQuery(
                    bray_ir::MirNullableQuery::new(
                        kind,
                        operand,
                        operand_type,
                        nullable_type,
                        result_type,
                    ),
                ))
            }
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn operand(&mut self) -> Result<MirOperand, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirOperand::Value(self.value_id()?)),
            1 => Ok(MirOperand::Constant {
                value: self.constant_value()?,
                ty: self.ty()?,
            }),
            5 => Ok(MirOperand::ConstantTerm {
                term: self.constant_term()?,
                ty: self.ty()?,
            }),
            2 => Ok(MirOperand::Immediate {
                value: self.immediate()?,
                ty: self.ty()?,
            }),
            3 => Ok(MirOperand::Copy(self.place()?)),
            4 => Ok(MirOperand::Move(self.place()?)),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn operands(&mut self) -> Result<Vec<MirOperand>, ExecutableTemplateDecodeError> {
        let count = self.count()?;
        let mut operands = self.items(count)?;

        for _ in 0..count {
            operands.push(self.operand()?);
        }

        Ok(operands)
    }

    fn frame_retention(
        &mut self,
    ) -> Result<bray_ir::MirFrameRetention, ExecutableTemplateDecodeError> {
        let broadcast = self.block_id()?;

        let affinity =
            bray_runtime_interface::ProtectedFrameAffinity::from_code(read_u32(&mut self.reader)?)
                .ok_or(ExecutableTemplateDecodeError::Malformed)?;

        let completion_cleanup = match read_u32(&mut self.reader)? {
            0 => false,
            1 => true,
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        let mut requirements = [Vec::new(), Vec::new(), Vec::new()];

        for lanes in &mut requirements {
            let lane_count = self.count()?;

            *lanes = self.items(lane_count)?;

            for _ in 0..lane_count {
                lanes.push(self.execution_lane()?);
            }
        }

        let storage_count = self.count()?;
        let mut storages = self.items(storage_count)?;

        for _ in 0..storage_count {
            storages.push(self.storage_id()?);
        }

        Ok(bray_ir::MirFrameRetention::new(broadcast, [], storages)
            .with_operation_requirements(requirements)
            .with_affinity(affinity)
            .with_completion_cleanup(completion_cleanup))
    }

    fn cleanup_collection(
        &mut self,
    ) -> Result<Option<bray_ir::MirCleanupCollection>, ExecutableTemplateDecodeError> {
        if read_bool(&mut self.reader)? {
            let collection = bray_ir::MirCleanupCollection::new(self.place()?, self.place()?);

            let retention = if read_bool(&mut self.reader)? {
                Some(std::sync::Arc::new(self.frame_retention()?))
            } else {
                None
            };

            Ok(Some(collection.with_retention(retention)))
        } else {
            Ok(None)
        }
    }

    fn optional_operand(&mut self) -> Result<Option<MirOperand>, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(None),
            1 => self.operand().map(Some),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn place(&mut self) -> Result<MirPlace, ExecutableTemplateDecodeError> {
        let storage = self.storage_id()?;
        let ty = self.ty()?;
        let count = self.count()?;
        let mut projections = self.items(count)?;

        for _ in 0..count {
            let kind = self.projection_kind()?;
            let source_type = self.ty()?;
            let result_type = self.ty()?;

            projections.push(MirProjection::new(kind, source_type, result_type));
        }

        Ok(MirPlace::new(storage, projections, ty))
    }

    fn projection_kind(&mut self) -> Result<MirProjectionKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirProjectionKind::Dereference),
            1 => {
                let symbol = self.symbol()?;

                let field = match symbol {
                    AnySymbolId::StructField(field) => bray_ir::MirFieldReference::Struct(field),
                    AnySymbolId::UnionPayloadField(field) => {
                        bray_ir::MirFieldReference::UnionPayload(field)
                    }
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                Ok(MirProjectionKind::Field(field))
            }
            2 => Ok(MirProjectionKind::TupleField(read_u32(&mut self.reader)?)),
            3 => Ok(MirProjectionKind::ElementFromStart(read_u32(
                &mut self.reader,
            )?)),
            4 => Ok(MirProjectionKind::ElementFromEnd(read_u32(
                &mut self.reader,
            )?)),
            5 => Ok(MirProjectionKind::Index(self.operand()?)),
            6 => Ok(MirProjectionKind::Slice {
                start: self.optional_operand()?,
                end: self.optional_operand()?,
            }),
            7 => Ok(MirProjectionKind::Variant(self.exact_symbol()?)),
            8 => Ok(MirProjectionKind::ActiveUnionPayloadField {
                variant: self.exact_symbol()?,
                field: self.exact_symbol()?,
            }),
            9 => Ok(MirProjectionKind::NullableValue),
            10 => Ok(MirProjectionKind::OwnedStorage),
            11 => Ok(MirProjectionKind::ActiveUnionPayloadElement {
                variant: self.exact_symbol()?,
                ordinal: bray_symbols::SymbolOrdinal::new(read_u32(&mut self.reader)?),
            }),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn immediate(&mut self) -> Result<MirImmediateValue, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirImmediateValue::Boolean(false)),
            1 => Ok(MirImmediateValue::Boolean(true)),
            2 => Ok(MirImmediateValue::Unit),
            3 => Ok(MirImmediateValue::NullableAbsent),
            4 => Ok(MirImmediateValue::EmptyPanicReport),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn store_kind(&mut self) -> Result<MirStoreKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirStoreKind::Initialize),
            1 => Ok(MirStoreKind::Assign),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn borrow_kind(&mut self) -> Result<bray_symbols::BorrowKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_symbols::BorrowKind::Shared),
            1 => Ok(bray_symbols::BorrowKind::Mutable),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn unary_operator(&mut self) -> Result<MirUnaryOperator, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirUnaryOperator::Negate),
            1 => Ok(MirUnaryOperator::Not),
            2 => Ok(MirUnaryOperator::BitwiseNot),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn binary_operator(&mut self) -> Result<MirBinaryOperator, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirBinaryOperator::Add),
            1 => Ok(MirBinaryOperator::Subtract),
            2 => Ok(MirBinaryOperator::Multiply),
            3 => Ok(MirBinaryOperator::Divide),
            4 => Ok(MirBinaryOperator::Remainder),
            5 => Ok(MirBinaryOperator::Equal),
            6 => Ok(MirBinaryOperator::NotEqual),
            7 => Ok(MirBinaryOperator::LessThan),
            8 => Ok(MirBinaryOperator::LessThanOrEqual),
            9 => Ok(MirBinaryOperator::GreaterThan),
            10 => Ok(MirBinaryOperator::GreaterThanOrEqual),
            11 => Ok(MirBinaryOperator::BitwiseAnd),
            12 => Ok(MirBinaryOperator::BitwiseOr),
            13 => Ok(MirBinaryOperator::BitwiseXor),
            14 => Ok(MirBinaryOperator::ShiftLeft),
            15 => Ok(MirBinaryOperator::ShiftRight),
            16 => Ok(MirBinaryOperator::Exponentiate),
            17 => Ok(MirBinaryOperator::ComplexMultiply),
            18 => Ok(MirBinaryOperator::ComplexDivide),
            19 => Ok(MirBinaryOperator::ComplexExponentiate),
            20 => Ok(MirBinaryOperator::RealExponentiate),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn aggregate_kind(&mut self) -> Result<MirAggregateKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirAggregateKind::Tuple),
            1 => Ok(MirAggregateKind::Array),
            2 => Ok(MirAggregateKind::RepeatedArray),
            3 => Ok(MirAggregateKind::NullablePresent),
            4 => Ok(MirAggregateKind::Range),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn numeric_conversion_kind(
        &mut self,
    ) -> Result<MirNumericConversionKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirNumericConversionKind::Truncate),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn call(&mut self) -> Result<MirCall, ExecutableTemplateDecodeError> {
        let cleanup = read_bool(&mut self.reader)?;

        let invocation = SemanticValue::decode(self)?;

        let target = match read_u32(&mut self.reader)? {
            5 => MirCallTarget::Lifecycle {
                role: match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirGeneratedLifecycleRole::Quiesce,
                    2 => bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer,
                    1 => bray_ir::MirGeneratedLifecycleRole::Destroy(
                        bray_ir::MirDestructionDisposition::Dynamic,
                    ),
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                },
                ty: self.ty()?,
            },
            0 => MirCallTarget::Direct(MirCallableReference::new(
                self.callable_instance()?,
                self.value()?,
            )),
            1 => MirCallTarget::Indirect {
                callee: self.operand()?,
                abi: self.value()?,
            },
            2 => MirCallTarget::Runtime(self.runtime_reference()?),
            4 => MirCallTarget::Predicate(match read_u32(&mut self.reader)? {
                0 => bray_ir::MirPredicateReference::Clause {
                    callable: MirCallableReference::new(
                        self.callable_instance()?,
                        self.value()?,
                    ),
                    ordinal: bray_symbols::SymbolOrdinal::new(read_u32(&mut self.reader)?),
                },
                1 => {
                    let symbol = self.symbol()?;

                    let definition =
                        bray_symbols::PredicateDefinitionSymbolId::try_from_any(symbol)
                            .ok_or(ExecutableTemplateDecodeError::Malformed)?;

                    bray_ir::MirPredicateReference::Predicate(
                        bray_symbols::PredicateInstanceData::new(definition, self.substitution()?),
                    )
                }
                2 => {
                    let term = self.constant_term()?;
                    let count = self.count()?;
                    let mut types = self.items(count)?;

                    for _ in 0..count {
                        types.push(self.ty()?);
                    }

                    bray_ir::MirPredicateReference::condition(term, types)
                }
                _ => return Err(ExecutableTemplateDecodeError::Malformed),
            }),
            3 => {
                let owner = match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirDefaultOwner::Callable(self.callable_selection()?),
                    1 => bray_ir::MirDefaultOwner::Type {
                        target: self.construction_target()?,
                        ty: self.ty()?,
                    },
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                let provider = match self.symbol()? {
                    AnySymbolId::StructFieldDefaultProvider(provider) => {
                        DefaultValueProvider::StructField(provider)
                    }
                    AnySymbolId::UnionPayloadDefaultProvider(provider) => {
                        DefaultValueProvider::UnionPayload(provider)
                    }
                    AnySymbolId::CallableParameterDefaultProvider(provider) => {
                        DefaultValueProvider::CallableParameter(provider)
                    }
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                MirCallTarget::DefaultValue { owner, provider }
            }
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        let result = self.call_result()?;
        let argument_count = self.count()?;
        let mut arguments = self.items(argument_count)?;

        for _ in 0..argument_count {
            arguments.push(self.call_argument()?);
        }

        let phase_behaviors = self.phase_behaviors()?;

        let dispatch_count = self.count()?;
        let mut dispatch_witnesses = self.items(dispatch_count)?;

        for _ in 0..dispatch_count {
            dispatch_witnesses.push(self.implementation()?);
        }

        let trait_dispatch = match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(self.trait_dispatch()?),
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        let intrinsic = self.call_intrinsic()?;

        let witness_count = self.count()?;
        let mut witnesses = self.items(witness_count)?;

        for _ in 0..witness_count {
            witnesses.push(SelectedImplementationWitness::new(
                self.implementation_requirement()?,
                self.implementation()?,
            ));
        }

        Ok(MirCall::imported(
            target,
            result,
            arguments,
            phase_behaviors,
            dispatch_witnesses,
            trait_dispatch,
            intrinsic,
            witnesses,
        )
        .with_cleanup(cleanup)
        .with_invocation(invocation))
    }

    fn call_intrinsic(
        &mut self,
    ) -> Result<Option<bray_ir::MirCallIntrinsic>, ExecutableTemplateDecodeError> {
        Ok(match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(bray_ir::MirCallIntrinsic::Unary(self.unary_operator()?)),
            2 => Some(bray_ir::MirCallIntrinsic::Binary(self.binary_operator()?)),
            3 => Some(bray_ir::MirCallIntrinsic::Conversion(self.ty()?)),
            4 => Some(bray_ir::MirCallIntrinsic::Comparison {
                less: self.exact_symbol()?,
                equal: self.exact_symbol()?,
                greater: self.exact_symbol()?,
            }),
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        })
    }

    fn callable_selection(
        &mut self,
    ) -> Result<bray_ir::MirCallableSelection, ExecutableTemplateDecodeError> {
        let reference = MirCallableReference::new(self.callable_instance()?, self.value()?);

        let dispatch = match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(self.trait_dispatch()?),
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        let intrinsic = self.call_intrinsic()?;
        let count = self.count()?;
        let mut witnesses = self.items(count)?;

        for _ in 0..count {
            witnesses.push(self.implementation()?);
        }

        Ok(bray_ir::MirCallableSelection::new(
            reference, dispatch, intrinsic, witnesses,
        ))
    }

    fn phase_behaviors(
        &mut self,
    ) -> Result<Option<CallablePhaseBehaviors>, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(None),
            1 => SemanticValue::decode(self).map(Some),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn outgoing_owner(
        &mut self,
    ) -> Result<bray_ir::MirOutgoingOwner, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_ir::MirOutgoingOwner::Value(self.ty()?)),
            1 => Ok(bray_ir::MirOutgoingOwner::Invocation {
                selection: self.callable_selection()?,
                result: self.call_result()?,
            }),
            2 => Ok(bray_ir::MirOutgoingOwner::FrameFactory(self.operand()?)),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn call_result(&mut self) -> Result<BoundCallResult, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(BoundCallResult::Immediate(self.ty()?)),
            1 => Ok(BoundCallResult::LazyFuture(BoundFutureConstruction::new(
                self.ty()?,
                self.ty()?,
            ))),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn call_argument(&mut self) -> Result<MirCallArgument, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirCallArgument::Receiver {
                parameter: self.exact_symbol()?,
                value: self.operand()?,
            }),
            1 => {
                let parameter = match read_u32(&mut self.reader)? {
                    0 => None,
                    1 => Some(self.exact_symbol()?),
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                Ok(MirCallArgument::Explicit {
                    parameter,
                    ordinal: read_u32(&mut self.reader)?,
                    value: self.operand()?,
                })
            }
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn construction_target(&mut self) -> Result<ConstructionTarget, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(ConstructionTarget::Struct(self.exact_symbol()?)),
            1 => Ok(ConstructionTarget::UnionVariant(self.exact_symbol()?)),
            2 => Ok(ConstructionTarget::TypeForm {
                callable: self.callable_instance()?,
                requirement: self.implementation_requirement()?,
                witness: self.implementation()?,
            }),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn construction_input(
        &mut self,
    ) -> Result<MirConstructionInput, ExecutableTemplateDecodeError> {
        Ok(MirConstructionInput::new(
            self.construction_input_id()?,
            read_u32(&mut self.reader)?,
            self.operand()?,
        ))
    }

    fn construction_input_id(
        &mut self,
    ) -> Result<ConstructionInputId, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(ConstructionInputId::StructField(self.exact_symbol()?)),
            1 => Ok(ConstructionInputId::UnionPayloadField(self.exact_symbol()?)),
            2 => Ok(ConstructionInputId::CallableParameter(self.exact_symbol()?)),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn conversion(&mut self) -> Result<SelectedConversion, ExecutableTemplateDecodeError> {
        let source_type = self.ty()?;
        let target_type = self.ty()?;

        let target = match read_u32(&mut self.reader)? {
            0 => ConversionTarget::Identity,
            1 => ConversionTarget::BuiltInScalar,
            2 => {
                let count = self.count()?;
                let mut conversions = self.items(count)?;

                for _ in 0..count {
                    conversions.push(self.conversion()?);
                }

                ConversionTarget::Composite(conversions.into())
            }
            3 => ConversionTarget::Trait {
                member: self.callable_instance()?,
                fulfillment: self.callable_instance()?,
                requirement: self.implementation_requirement()?,
                witness: self.implementation()?,
            },
            4 => ConversionTarget::TraitConstraint {
                member: self.callable_instance()?,
                requirement: self.implementation_requirement()?,
                dispatch: self.trait_dispatch()?,
            },
            5 => ConversionTarget::CVariadicPromotion,
            6 => ConversionTarget::NullablePresent,
            7 => ConversionTarget::CallableContract,
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        Ok(SelectedConversion::new(source_type, target_type, target))
    }

    fn pattern_projection(&mut self) -> Result<PatternProjection, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(PatternProjection::ProductField(self.exact_symbol()?)),
            1 => Ok(PatternProjection::TupleElement(SymbolOrdinal::new(
                read_u32(&mut self.reader)?,
            ))),
            2 => Ok(PatternProjection::ActiveUnionPayloadField {
                variant: self.exact_symbol()?,
                field: self.exact_symbol()?,
            }),
            3 => Ok(PatternProjection::ElementFromStart(SymbolOrdinal::new(
                read_u32(&mut self.reader)?,
            ))),
            4 => Ok(PatternProjection::ElementFromEnd(SymbolOrdinal::new(
                read_u32(&mut self.reader)?,
            ))),
            5 => Ok(PatternProjection::NullableValue),
            6 => Ok(PatternProjection::OwnedTarget),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn pattern_operation(&mut self) -> Result<PatternOperation, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(PatternOperation::Observe),
            1 => Ok(PatternOperation::SharedBorrow),
            2 => Ok(PatternOperation::MutableBorrow),
            3 => Ok(PatternOperation::Consume),
            4 => Ok(PatternOperation::Copy),
            5 => Ok(PatternOperation::Recovered),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn memory_operation(&mut self) -> Result<MirMemoryOperation, ExecutableTemplateDecodeError> {
        let kind = self.memory_kind()?;
        let operands = self.operands()?;
        let type_count = self.count()?;
        let mut operand_types = self.items(type_count)?;

        for _ in 0..type_count {
            operand_types.push(self.ty()?);
        }

        let result_type = match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(self.ty()?),
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        validate_decoded_protected_memory_types(
            &kind,
            &operand_types,
            result_type,
            self.semantics,
        )?;

        validate_decoded_atomic_result(&kind, result_type, self.semantics)?;

        let operation = MirMemoryOperation::new(kind, operands, operand_types, result_type)
            .with_inline_assembly_symbols(self.callable_references()?);

        Ok(operation)
    }

    fn memory_kind(&mut self) -> Result<CheckedMemoryOperationKind, ExecutableTemplateDecodeError> {
        use bray_bound_tree::CheckedMemoryOperationKind as Kind;

        match read_u32(&mut self.reader)? {
            59 => Ok(Kind::UninitFrom {
                element: self.ty()?,
            }),
            48 => Ok(Kind::UninitNew {
                element: self.ty()?,
            }),
            49 => Ok(Kind::UninitPointer {
                kind: self.memory_address_kind()?,
                element: self.ty()?,
            }),
            50 => Ok(Kind::UninitWrite {
                element: self.ty()?,
            }),
            51 => Ok(Kind::UninitAssumeInitialized {
                element: self.ty()?,
            }),
            52 => Ok(Kind::UninitMove {
                element: self.ty()?,
            }),
            53 => Ok(Kind::BorrowFrom {
                kind: self.memory_address_kind()?,
                pointee: self.ty()?,
            }),
            0 => Ok(Kind::Address {
                kind: self.memory_address_kind()?,
                pointee: self.ty()?,
            }),
            1 => Ok(Kind::Null {
                pointee: self.ty()?,
            }),
            2 => Ok(Kind::IsNull {
                pointee: self.ty()?,
            }),
            60 => Ok(Kind::ByteAddress {
                pointee: self.ty()?,
            }),
            3 => Ok(Kind::Offset {
                unit: self.memory_offset_unit()?,
                pointee: self.ty()?,
            }),
            4 => Ok(Kind::Reinterpret {
                source: self.ty()?,
                target: self.ty()?,
            }),
            54 => Ok(Kind::CallableFromPointer {
                callable: self.ty()?,
            }),
            55 => Ok(Kind::PointerFromCallable {
                callable: self.ty()?,
            }),
            5 => Ok(Kind::Read {
                pointee: self.ty()?,
                kind: self.memory_read_kind()?,
            }),
            6 => Ok(Kind::Write {
                pointee: self.ty()?,
            }),
            7 => Ok(Kind::Copy {
                pointee: self.ty()?,
                kind: self.memory_copy_kind()?,
            }),
            8 => Ok(Kind::LayoutQuery {
                ty: self.ty()?,
                kind: self.memory_layout_query_kind()?,
            }),
            9 => Ok(Kind::RawAllocate),
            57 => Ok(Kind::RawBufferPush {
                element: self.ty()?,
            }),
            58 => Ok(Kind::RawBufferPop {
                element: self.ty()?,
            }),
            56 => Ok(Kind::RawBufferAllocate),
            10 => Ok(Kind::RawDeallocate),
            11 => Ok(Kind::Allocate),
            12 => Ok(Kind::Deallocate),
            13 => Ok(Kind::RawBufferCapacity),
            14 => Ok(Kind::RawBufferInitializedCount),
            15 => Ok(Kind::RawBufferPointer),
            16 => Ok(Kind::RawBufferInitializedSlice),
            17 => Ok(Kind::RawBufferInitializedSliceMut),
            18 => Ok(Kind::RawBufferSparePointer {
                element: self.ty()?,
            }),
            19 => Ok(Kind::RawBufferSetInitializedCount),
            20 => Ok(Kind::RawBufferRelease {
                element: self.ty()?,
            }),
            21 => Ok(Kind::RawBufferReplace {
                element: self.ty()?,
            }),
            22 => Ok(Kind::ByteBufferFill),
            23 => Ok(Kind::RawBufferRelocate {
                element: self.ty()?,
            }),
            24 => Ok(Kind::ByteBufferRead),
            25 => Ok(Kind::SequenceLength),
            26 => Ok(Kind::CallbackState { state: self.ty()? }),
            28 => Ok(Kind::VolatileRead {
                pointee: self.ty()?,
                address_space: self.volatile_address_space()?,
                kind: self.memory_read_kind()?,
            }),
            29 => Ok(Kind::VolatileWrite {
                pointee: self.ty()?,
                address_space: self.volatile_address_space()?,
            }),
            30 => Ok(Kind::ExposeAddress {
                pointee: self.ty()?,
            }),
            31 => Ok(Kind::FromExposedAddress {
                pointee: self.ty()?,
            }),
            32 => Ok(Kind::CompareAddress {
                pointee: self.ty()?,
                comparison: self.pointer_address_comparison()?,
            }),
            33 => self.fence(),
            34 => Ok(Kind::CatastrophicAbort),
            35 => Ok(Kind::DebuggerTrap),
            36 => Ok(Kind::UnreachableTermination),
            37 => Ok(Kind::SpinLoopHint),
            38 => Ok(Kind::TargetFeatureEnabled {
                feature: self.constant_value()?,
            }),
            39 => self.inline_assembly(),
            40 => Ok(Kind::AtomicInitialize { value: self.ty()? }),
            41 => decoded_atomic_kind(Kind::AtomicLoad {
                value: self.ty()?,
                order: self.atomic_order()?,
            }),
            42 => decoded_atomic_kind(Kind::AtomicStore {
                value: self.ty()?,
                order: self.atomic_order()?,
            }),
            43 => decoded_atomic_kind(Kind::AtomicExchange {
                value: self.ty()?,
                order: self.atomic_order()?,
            }),
            44 => decoded_atomic_kind(Kind::AtomicCompareExchange {
                value: self.ty()?,
                weak: read_bool(&mut self.reader)?,
                success: self.atomic_order()?,
                failure: self.atomic_order()?,
            }),
            45 => decoded_atomic_kind(Kind::AtomicFetch {
                value: self.ty()?,
                kind: self.atomic_fetch_kind()?,
                order: self.atomic_order()?,
            }),
            46 => decoded_atomic_kind(Kind::AtomicWait {
                value: self.ty()?,
                order: self.atomic_order()?,
            }),
            47 => Ok(Kind::AtomicNotify {
                value: self.ty()?,
                all: read_bool(&mut self.reader)?,
            }),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn memory_offset_unit(&mut self) -> Result<bray_bound_tree::MemoryOffsetUnit, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_bound_tree::MemoryOffsetUnit::Element),
            1 => Ok(bray_bound_tree::MemoryOffsetUnit::Byte),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn memory_read_kind(&mut self) -> Result<bray_bound_tree::MemoryReadKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_bound_tree::MemoryReadKind::Copy),
            1 => Ok(bray_bound_tree::MemoryReadKind::Move),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn memory_copy_kind(&mut self) -> Result<bray_bound_tree::MemoryCopyKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_bound_tree::MemoryCopyKind::NonOverlapping),
            1 => Ok(bray_bound_tree::MemoryCopyKind::Overlapping),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn memory_layout_query_kind(&mut self) -> Result<bray_bound_tree::MemoryLayoutQueryKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_bound_tree::MemoryLayoutQueryKind::Size),
            1 => Ok(bray_bound_tree::MemoryLayoutQueryKind::Alignment),
            2 => Ok(bray_bound_tree::MemoryLayoutQueryKind::Stride),
            3 => Ok(bray_bound_tree::MemoryLayoutQueryKind::Layout),
            4 => Ok(bray_bound_tree::MemoryLayoutQueryKind::Trailing),
            5 => Ok(bray_bound_tree::MemoryLayoutQueryKind::LayoutStatus),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn volatile_address_space(&mut self) -> Result<bray_bound_tree::VolatileAddressSpace, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_bound_tree::VolatileAddressSpace::Host),
            1 => Ok(bray_bound_tree::VolatileAddressSpace::Device),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn pointer_address_comparison(&mut self) -> Result<bray_bound_tree::PointerAddressComparison, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_bound_tree::PointerAddressComparison::Equal),
            1 => Ok(bray_bound_tree::PointerAddressComparison::Less),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn atomic_fetch_kind(&mut self) -> Result<bray_bound_tree::AtomicFetchKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_bound_tree::AtomicFetchKind::Add),
            1 => Ok(bray_bound_tree::AtomicFetchKind::Subtract),
            2 => Ok(bray_bound_tree::AtomicFetchKind::And),
            3 => Ok(bray_bound_tree::AtomicFetchKind::Or),
            4 => Ok(bray_bound_tree::AtomicFetchKind::Xor),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn fence(&mut self) -> Result<CheckedMemoryOperationKind, ExecutableTemplateDecodeError> {
        let compiler_only = read_bool(&mut self.reader)?;

        let Some(order) = MemoryOrder::from_u64(u64::from(read_u32(&mut self.reader)?))
        else {
            return Err(ExecutableTemplateDecodeError::Malformed);
        };

        if !order.valid_for_fence() {
            return Err(ExecutableTemplateDecodeError::Malformed);
        }

        Ok(CheckedMemoryOperationKind::Fence {
            compiler_only,
            order,
        })
    }

    fn inline_assembly(&mut self) -> Result<CheckedMemoryOperationKind, ExecutableTemplateDecodeError> {
        let inputs = self.ty()?;

        let output = match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(self.ty()?),
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        let labels = match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(self.ty()?),
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        let contract = self.inline_assembly_contract(output.is_some())?;

        self.validate_inline_assembly_types(inputs, output, labels, contract)?;
        self.charge_items::<InlineAssemblyContract>(1)?;

        Ok(CheckedMemoryOperationKind::InlineAssembly {
            inputs,
            output,
            labels,
            contract: contract.into(),
        })
    }

    fn atomic_order(&mut self) -> Result<MemoryOrder, ExecutableTemplateDecodeError> {
        MemoryOrder::from_u64(u64::from(read_u32(&mut self.reader)?))
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn memory_address_kind(
        &mut self,
    ) -> Result<bray_bound_tree::MemoryAddressKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(bray_bound_tree::MemoryAddressKind::Shared),
            1 => Ok(bray_bound_tree::MemoryAddressKind::Mutable),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn text_operation(&mut self) -> Result<MirTextOperation, ExecutableTemplateDecodeError> {
        let kind = self.text_kind()?;
        let operands = self.operands()?;
        let type_count = self.count()?;
        let mut operand_types = self.items(type_count)?;

        for _ in 0..type_count {
            operand_types.push(self.ty()?);
        }

        let result_type = match read_u32(&mut self.reader)? {
            0 => None,
            1 => Some(self.ty()?),
            _ => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        Ok(MirTextOperation::new(
            kind,
            operands,
            operand_types,
            result_type,
        ))
    }

    fn inline_assembly_contract(
        &mut self,
        has_normal_output: bool,
    ) -> Result<InlineAssemblyContract, ExecutableTemplateDecodeError> {
        let (template, template_text) = self.string_constant_value()?;

        let (constraints, constraint_text) = self.string_constant_value()?;

        let (clobbers, _) = self.string_constant_value()?;

        let (features, _) = self.string_constant_value()?;

        let (options, option_bits) = self.integer_constant_value()?;

        if !assembly_options_valid(option_bits, has_normal_output) {
            return Err(ExecutableTemplateDecodeError::Malformed);
        }

        let count = self.count()?;

        if count > MAX_INLINE_ASSEMBLY_OPERANDS {
            return Err(ExecutableTemplateDecodeError::Malformed);
        }

        let mut operands = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        for destination in operands.iter_mut().take(count) {
            let kind = match read_u32(&mut self.reader)? {
                0 => InlineAssemblyOperandKind::Input,
                1 => InlineAssemblyOperandKind::LateOutput,
                2 => InlineAssemblyOperandKind::Output,
                3 => InlineAssemblyOperandKind::InOut,
                4 => InlineAssemblyOperandKind::EarlyInOut,
                5 => InlineAssemblyOperandKind::Immediate,
                6 => InlineAssemblyOperandKind::Symbol,
                7 => InlineAssemblyOperandKind::Memory,
                8 => InlineAssemblyOperandKind::Label,
                _ => return Err(ExecutableTemplateDecodeError::Malformed),
            };

            let ty = self.ty()?;
            let input = self.optional_u16()?;
            let runtime_input = self.optional_u16()?;
            let output = self.optional_u16()?;

            let constant = match read_u32(&mut self.reader)? {
                0 => None,
                1 => Some(self.integer_constant_value()?.0),
                _ => return Err(ExecutableTemplateDecodeError::Malformed),
            };

            let start = self
                .reader
                .read_u16()
                .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

            let length = self
                .reader
                .read_u16()
                .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

            *destination = Some(InlineAssemblyOperand::new(
                kind,
                ty,
                input,
                runtime_input,
                output,
                constant,
                None,
                start,
                length,
            ));
        }

        let count = u8::try_from(count).map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        decoded_inline_assembly_contract(
            template,
            constraints,
            clobbers,
            features,
            options,
            operands,
            count,
            &template_text,
            &constraint_text,
        )
    }

    fn validate_inline_assembly_types(
        &self,
        inputs: bray_symbols::TypeId,
        output: Option<bray_symbols::TypeId>,
        labels: Option<bray_symbols::TypeId>,
        contract: InlineAssemblyContract,
    ) -> Result<(), ExecutableTemplateDecodeError> {
        let (input_count, output_count, label_count) = assembly_type_counts(contract);

        let inputs = self.assembly_tuple_elements(Some(inputs), input_count)?;
        let outputs = self.assembly_tuple_elements(output, output_count)?;
        let labels = self.assembly_tuple_elements(labels, label_count)?;

        decoded_inline_assembly_types(contract, &inputs, &outputs, &labels)
    }

    fn validate_inline_assembly_value_types(
        &self,
        inputs: bray_symbols::TypeId,
        output: Option<bray_symbols::TypeId>,
        contract: InlineAssemblyContract,
    ) -> Result<(), ExecutableTemplateDecodeError> {
        let (input_count, output_count, _) = assembly_type_counts(contract);

        let inputs = self.assembly_tuple_elements(Some(inputs), input_count)?;
        let outputs = self.assembly_tuple_elements(output, output_count)?;

        decoded_inline_assembly_value_types(contract, &inputs, &outputs)
    }

    fn assembly_tuple_elements(
        &self,
        ty: Option<bray_symbols::TypeId>,
        expected: usize,
    ) -> Result<Vec<bray_symbols::TypeId>, ExecutableTemplateDecodeError> {
        let elements = match ty {
            Some(ty) => self
                .semantics
                .assembly_value_element_types(ty)
                .ok_or(ExecutableTemplateDecodeError::Malformed)?,
            None if expected == 0 => Vec::new(),
            None => return Err(ExecutableTemplateDecodeError::Malformed),
        };

        if elements.len() != expected {
            return Err(ExecutableTemplateDecodeError::Malformed);
        }

        Ok(elements)
    }

    fn optional_u16(&mut self) -> Result<Option<u16>, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(None),
            1 => self
                .reader
                .read_u16()
                .map(Some)
                .map_err(|_| ExecutableTemplateDecodeError::Malformed),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn callable_references(
        &mut self,
    ) -> Result<Vec<MirCallableReference>, ExecutableTemplateDecodeError> {
        let count = self.count()?;
        let mut references = self.items(count)?;

        for _ in 0..count {
            references.push(MirCallableReference::new(
                self.callable_instance()?,
                self.value()?,
            ));
        }

        Ok(references)
    }

    fn text_kind(&mut self) -> Result<MirTextOperationKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirTextOperationKind::ScalarCount),
            1 => Ok(MirTextOperationKind::IsEmpty),
            2 => Ok(MirTextOperationKind::Equals),
            3 => Ok(MirTextOperationKind::ScalarAt),
            4 => Ok(MirTextOperationKind::ScalarSlice),
            5 => Ok(MirTextOperationKind::Utf8),
            6 => Ok(MirTextOperationKind::FromUtf8),
            7 => Ok(MirTextOperationKind::CharacterScalarValue),
            8 => Ok(MirTextOperationKind::CharacterFromScalarValue),
            9 => Ok(MirTextOperationKind::CharacterUtf8Length),
            10 => Ok(MirTextOperationKind::CharacterUtf8Byte),
            11 => Ok(MirTextOperationKind::CharacterIsAlphabetic),
            12 => Ok(MirTextOperationKind::CharacterIsNumeric),
            13 => Ok(MirTextOperationKind::CharacterIsWhitespace),
            14 => Ok(MirTextOperationKind::Release),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn panic_cause(&mut self) -> Result<MirPanicCause, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirPanicCause::Message(self.operand()?)),
            1 => Ok(MirPanicCause::Assertion(self.optional_operand()?)),
            2 => Ok(MirPanicCause::ExplicitTestFailure(self.operand()?)),
            3 => Ok(MirPanicCause::MemoryLayoutSizeOverflow),
            4 => Ok(MirPanicCause::MemoryLayoutUnsupportedAlignment),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn async_operation(
        &mut self,
    ) -> Result<bray_ir::MirAsyncOperation, ExecutableTemplateDecodeError> {
        use bray_ir::MirAsyncOperation as Operation;

        match read_u32(&mut self.reader)? {
            0 => {
                let frame = self.frame_reference()?;

                let initializer = match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirFrameInitializer::Callable(self.call()?),
                    1 => bray_ir::MirFrameInitializer::TaskObservation {
                        task: self.operand()?,
                        result: BoundFutureConstruction::new(self.ty()?, self.ty()?),
                        variants: self.run_result_variants()?,
                        runtime: self.runtime_reference()?,
                        request_cancellation: read_bool(&mut self.reader)?,
                    },
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                Ok(Operation::CreateFrame { frame, initializer })
            }
            1 => Ok(Operation::MoveInactiveFrame {
                frame: self.frame_reference()?,
                source: self.place()?,
                destination: self.place()?,
            }),
            2 => Ok(Operation::ResumeFrame {
                frame: self.frame_id()?,
                state: bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?),
                storage: self.storage_id()?,
                runtime: self.runtime_reference()?,
            }),
            3 => Ok(Operation::ComposeAwaitedFrame {
                parent: self.frame_id()?,
                child: self.frame_reference()?,
                resume_state: bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?),
                frame: self.operand()?,
                composition: match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirFrameComposition::Completion(self.storage_id()?),
                    1 => bray_ir::MirFrameComposition::Abandon,
                    2 => bray_ir::MirFrameComposition::Quiesce,
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                },
            }),
            4 => Ok(Operation::CommitAwaitedCompletion {
                child: self.frame_reference()?,
                completion: read_optional(&mut self.reader, read_u32)?
                    .map(|slot| MirStorageId::from_slot(self.unit, slot)),
            }),
            5 => Ok(Operation::StartTask {
                frame: self.frame_reference()?,
                value: self.operand()?,
                allocation: self.runtime_reference()?,
                start: self.runtime_reference()?,
            }),
            6 => Ok(Operation::RequestTaskCancellation {
                task: self.place()?,
                runtime: self.runtime_reference()?,
            }),
            7 => Ok(Operation::ObserveCurrentRunCancellation {
                runtime: self.runtime_reference()?,
            }),
            8 => Ok(Operation::ResolveTask {
                task: self.place()?,
                variants: self.run_result_variants()?,
                runtime: self.runtime_reference()?,
            }),
            9 => {
                let state = match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirTaskTerminalState::Completed {
                        value: self.operand()?,
                        report: self.optional_operand()?,
                    },
                    1 => bray_ir::MirTaskTerminalState::Cancelled(self.operand()?),
                    2 => bray_ir::MirTaskTerminalState::Panicked(self.operand()?),
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                Ok(Operation::PublishTerminalState {
                    state,
                    runtime: self.runtime_reference()?,
                })
            }
            10 => Ok(Operation::BroadcastInactiveFrame {
                frame: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            11 => Ok(Operation::DestroyInactiveFrame {
                frame: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            12 => Ok(Operation::TransferCleanupIncident {
                incident: self.place()?,
                report: self.place()?,
                producer: MirCallableReference::new(
                    self.callable_instance()?,
                    self.value()?,
                ),
                invocation: self.call_result()?,
                runtime: self.runtime_reference()?,
            }),
            13 => Ok(Operation::DestroyTerminalTask {
                task: self.operand()?,
            }),
            14 => Ok(Operation::ObserveFrameCancellation),
            15 => Ok(Operation::ResolveInactiveFrame {
                frame: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            16 => Ok(Operation::QuiesceInactiveFrame {
                frame: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn run_result_variants(
        &mut self,
    ) -> Result<bray_ir::MirRunResultVariants, ExecutableTemplateDecodeError> {
        Ok(bray_ir::MirRunResultVariants::new(
            self.exact_symbol()?,
            self.exact_symbol()?,
            self.exact_symbol()?,
        ))
    }

    fn frame_reference(&mut self) -> Result<MirFrameReference, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirFrameReference::Known(self.frame_id()?)),
            1 => Ok(MirFrameReference::Erased),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn terminator(&mut self) -> Result<MirTerminatorKind, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirTerminatorKind::Goto(self.edge()?)),
            1 => Ok(MirTerminatorKind::Branch {
                condition: self.operand()?,
                then_edge: self.edge()?,
                else_edge: self.edge()?,
            }),
            2 => Ok(MirTerminatorKind::PatternBranch {
                subject: self.operand()?,
                predicate: self.pattern_predicate()?,
                matched: self.edge()?,
                unmatched: self.edge()?,
            }),
            4 => {
                let discriminant = self.operand()?;
                let count = self.count()?;
                let mut cases = self.items(count)?;

                for _ in 0..count {
                    cases.push(MirSwitchCase::new(self.constant_value()?, self.edge()?));
                }

                Ok(MirTerminatorKind::Switch {
                    discriminant,
                    cases: cases.into(),
                    otherwise: self.edge()?,
                })
            }
            5 => Ok(MirTerminatorKind::Return {
                value: self.optional_operand()?,
                report: self.optional_operand()?,
            }),
            6 => Ok(MirTerminatorKind::Unreachable),
            7 => {
                let kind = match read_u32(&mut self.reader)? {
                    0 => bray_ir::MirSuspensionKind::Awaited,
                    1 => bray_ir::MirSuspensionKind::Yield,
                    2 => bray_ir::MirSuspensionKind::TaskEvent,
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                Ok(MirTerminatorKind::Suspend {
                    kind,
                    payload: self.optional_operand()?,
                    resume_state: bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?),
                    resume: self.edge()?,
                    cancellation: self.cleanup_edge()?,
                    registration: self.runtime_reference()?,
                    wake: self.runtime_reference()?,
                })
            }
            8 => {
                let result = self.operand()?;
                let completed = (self.exact_symbol()?, self.edge()?);
                let panicked = (self.exact_symbol()?, self.cleanup_edge()?);
                let cancelled = (self.exact_symbol()?, self.cleanup_edge()?);

                Ok(MirTerminatorKind::ForwardRunResult {
                    result,
                    edges: bray_ir::MirRunResultEdges::new(completed, panicked, cancelled),
                })
            }
            9 => Ok(MirTerminatorKind::BeginCleanup(self.cleanup_edge()?)),
            10 => Ok(MirTerminatorKind::ContinueCleanup(self.cleanup_edge()?)),
            11 => Ok(MirTerminatorKind::Panic {
                report: self.operand()?,
                cleanup: self.cleanup_edge()?,
            }),
            12 => Ok(MirTerminatorKind::PropagatePanic {
                report: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            13 => Ok(MirTerminatorKind::PropagateCancellation {
                report: self.operand()?,
                runtime: self.runtime_reference()?,
            }),
            14 => Ok(MirTerminatorKind::CancelCurrentRun {
                cleanup: self.cleanup_edge()?,
            }),
            15 => {
                let contract = self.inline_assembly_contract(true)?;
                let inputs = self.operand()?;
                let inputs_type = self.ty()?;
                let output_type = self.ty()?;

                self.validate_inline_assembly_value_types(
                    inputs_type,
                    Some(output_type),
                    contract,
                )?;

                let normal = self.block_id()?;
                let alternate_count = self.count()?;
                let mut alternates = self.items(alternate_count)?;

                for _ in 0..alternate_count {
                    alternates.push(self.block_id()?);
                }

                Ok(MirTerminatorKind::InlineAssembly(Box::new(
                    bray_ir::MirInlineAssemblyTerminator::new(
                        contract,
                        inputs,
                        inputs_type,
                        output_type,
                        normal,
                        alternates,
                        self.callable_references()?,
                    ),
                )))
            }
            16 => Ok(MirTerminatorKind::RangeIterate {
                cursor: self.place()?,
                element_type: self.ty()?,
                item: self.block_id()?,
                exhausted: self.edge()?,
            }),
            18 => Ok(MirTerminatorKind::TakeCallReport {
                completed: self.edge()?,
                report: self.place()?,
            }),
            17 => Ok(MirTerminatorKind::CheckCallOutcome {
                completed: self.edge()?,
                panicked: bray_ir::MirCallFailureEdge::new(self.block_id()?, self.place()?),
                cancelled: bray_ir::MirCallFailureEdge::new(self.block_id()?, self.place()?),
                completed_report: if read_bool(&mut self.reader)? {
                    Some(self.place()?)
                } else {
                    None
                },
            }),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn edge(&mut self) -> Result<MirEdge, ExecutableTemplateDecodeError> {
        Ok(MirEdge::new(self.block_id()?, self.operands()?))
    }

    fn cleanup_edge(&mut self) -> Result<MirCleanupEdge, ExecutableTemplateDecodeError> {
        Ok(MirCleanupEdge::new(self.cleanup_phase()?, self.edge()?))
    }

    fn cleanup_phase(&mut self) -> Result<MirCleanupPhase, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirCleanupPhase::TaskCancellation),
            1 => Ok(MirCleanupPhase::LifecycleResolution),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn pattern_predicate(&mut self) -> Result<MirPatternPredicate, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(MirPatternPredicate::Literal(self.constant_value()?)),
            1 => Ok(MirPatternPredicate::Constant(self.constant_term()?)),
            2 => Ok(MirPatternPredicate::NullableAbsent),
            3 => Ok(MirPatternPredicate::NullablePresent),
            4 => Ok(MirPatternPredicate::ActiveUnionVariant(
                self.exact_symbol()?,
            )),
            5 => Ok(MirPatternPredicate::ProductShape(self.exact_symbol()?)),
            6 => Ok(MirPatternPredicate::TupleShape(read_u32(&mut self.reader)?)),
            7 => Ok(MirPatternPredicate::ArrayShape(read_u32(&mut self.reader)?)),
            8 => Ok(MirPatternPredicate::OwnedTarget),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn runtime_reference(&mut self) -> Result<MirRuntimeReference, ExecutableTemplateDecodeError> {
        let role = RuntimeAbiRole::ALL
            .get(index(read_u32(&mut self.reader)?)?)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)?;

        let version = self.runtime_version()?;

        Ok(MirRuntimeReference::new(role, version))
    }

    fn runtime_version(&mut self) -> Result<RuntimeAbiVersion, ExecutableTemplateDecodeError> {
        let major = self
            .reader
            .read_u16()
            .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        let minor = self
            .reader
            .read_u16()
            .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        Ok(RuntimeAbiVersion::new(major, minor))
    }

    fn execution_lane(
        &mut self,
    ) -> Result<ExecutionLaneRequirement, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(ExecutionLaneRequirement::Blocking),
            1 => Ok(ExecutionLaneRequirement::Compute),
            2 => Ok(ExecutionLaneRequirement::MainThread),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn cleanup_continuation(
        &mut self,
    ) -> Result<Option<bray_ir::MirCleanupContinuation>, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(None),
            1 => {
                let context = self.storage_id()?;
                let selector = self.place()?;
                let count = self.count()?;
                let mut entries = self.items(count)?;

                for _ in 0..count {
                    let handoff = self.block_id()?;
                    let ordinary = self.block_id()?;
                    let abandoned = self.block_id()?;

                    let initial = match read_u32(&mut self.reader)? {
                        0 => false,
                        1 => true,
                        _ => return Err(ExecutableTemplateDecodeError::Malformed),
                    };

                    entries.push(bray_ir::MirCleanupEntry::new(
                        handoff, ordinary, abandoned, initial,
                    ));
                }

                Ok(Some(bray_ir::MirCleanupContinuation::new(
                    context, selector, entries,
                )))
            }
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn frame_descriptor(
        &mut self,
    ) -> Result<Option<MirFrameDescriptor>, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => Ok(None),
            1 => {
                let frame = self.frame_id()?;
                let abi_version = self.runtime_version()?;
                let mut versions = Vec::with_capacity(ProtectedFrameAbiOperation::ALL.len());

                for _ in ProtectedFrameAbiOperation::ALL {
                    versions.push(self.runtime_version()?);
                }

                let frame_abi = ProtectedFrameAbiVersions::new(
                    versions[0],
                    versions[1],
                    versions[2],
                    versions[3],
                    versions[4],
                );

                let result_type = self.ty()?;

                let completion_state = match read_u32(&mut self.reader)? {
                    0 => None,
                    1 => Some(bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?)),
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                let capture_cleanup = match read_u32(&mut self.reader)? {
                    0 => None,
                    1 => Some((
                        bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?),
                        bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?),
                    )),
                    _ => return Err(ExecutableTemplateDecodeError::Malformed),
                };

                let state_count = self.count()?;
                let mut states = self.items(state_count)?;

                for _ in 0..state_count {
                    let state = bray_ir::MirFrameStateId::new(read_u32(&mut self.reader)?);
                    let entry = self.block_id()?;

                    states.push(MirFrameState::new(state, entry, self.frame_retention()?));
                }

                let mut entries = BTreeSet::new();

                if states.is_empty()
                    || capture_cleanup.is_some_and(|(quiescence, destruction)| {
                        quiescence == destruction
                            || [quiescence, destruction]
                                .into_iter()
                                .any(|entry| !states.iter().any(|state| state.state() == entry))
                    })
                    || completion_state.is_some_and(|completion| {
                        !states.iter().any(|state| state.state() == completion)
                    })
                    || states.iter().enumerate().any(|(ordinal, state)| {
                        u32::try_from(ordinal).ok() != Some(state.state().raw())
                    })
                    || states.iter().any(|state| !entries.insert(state.entry()))
                {
                    return Err(ExecutableTemplateDecodeError::Malformed);
                }

                MirFrameDescriptor::new(
                    frame,
                    abi_version,
                    frame_abi,
                    result_type,
                    completion_state,
                    states,
                )
                .map(|descriptor| Some(descriptor.with_capture_cleanup(capture_cleanup)))
                .map_err(|_| ExecutableTemplateDecodeError::Malformed)
            }
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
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
            10 => Ok(MirStorageKind::BorrowedParameter(read_u32(
                &mut self.reader,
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

    fn slots(&mut self) -> Result<Vec<u32>, ExecutableTemplateDecodeError> {
        let count = self.count()?;
        let mut slots = self.items(count)?;

        for _ in 0..count {
            slots.push(read_u32(&mut self.reader)?);
        }

        Ok(slots)
    }

    fn slot(&mut self, table: TemplateTable) -> Result<usize, ExecutableTemplateDecodeError> {
        let slot = read_u32(&mut self.reader)?;

        let slot = match self.slots {
            Some(slots) => slots.slot(table, slot).ok_or(ExecutableTemplateDecodeError::Malformed)?,
            None => slot,
        };

        index(slot)
    }

    fn ty(&mut self) -> Result<bray_symbols::TypeId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::Type)?;

        self.semantics
            .types()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn constant_value(
        &mut self,
    ) -> Result<bray_symbols::ConstantValueId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::ConstantValue)?;

        self.semantics
            .constant_values()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn string_constant_value(
        &mut self,
    ) -> Result<(bray_symbols::ConstantValueId, std::sync::Arc<str>), ExecutableTemplateDecodeError>
    {
        let (value, payload) = self.assembly_constant_value(AssemblyConstantRole::Text)?;

        match payload {
            AssemblyConstantPayload::Text(text) => Ok((value, text)),
            AssemblyConstantPayload::Integer(_) => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn integer_constant_value(
        &mut self,
    ) -> Result<(bray_symbols::ConstantValueId, u64), ExecutableTemplateDecodeError> {
        let (value, payload) = self.assembly_constant_value(AssemblyConstantRole::Integer)?;

        match payload {
            AssemblyConstantPayload::Integer(integer) => Ok((value, integer)),
            AssemblyConstantPayload::Text(_) => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn assembly_constant_value(
        &mut self,
        role: AssemblyConstantRole,
    ) -> Result<
        (bray_symbols::ConstantValueId, AssemblyConstantPayload),
        ExecutableTemplateDecodeError,
    > {
        let slot = self.slot(TemplateTable::ConstantValue)?;

        let value = self
            .semantics
            .constant_values()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)?;

        let kind = self
            .semantics
            .interface_constant_values()
            .get(slot)
            .map(crate::InterfaceConstantValue::kind)
            .ok_or(ExecutableTemplateDecodeError::Malformed)?;

        assembly_constant_payload(role, kind)
            .map(|payload| (value, payload))
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn constant_term(
        &mut self,
    ) -> Result<bray_symbols::ConstantTermId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::ConstantTerm)?;

        self.semantics
            .constant_terms()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn substitution(
        &mut self,
    ) -> Result<bray_symbols::GenericSubstitutionId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::Substitution)?;

        self.semantics
            .substitutions()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn trait_application(
        &mut self,
    ) -> Result<bray_symbols::TraitApplicationId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::TraitApplication)?;

        self.semantics
            .trait_applications()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn implementation(
        &mut self,
    ) -> Result<bray_symbols::ImplementationInstanceId, ExecutableTemplateDecodeError> {
        let slot = self.slot(TemplateTable::ImplementationInstance)?;

        self.semantics
            .implementation_instances()
            .get(slot)
            .copied()
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn symbol(&mut self) -> Result<AnySymbolId, ExecutableTemplateDecodeError> {
        let reference = read_symbol_reference(&mut self.reader, &mut self.semantic)?;

        self.symbols
            .resolve(&reference)
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn exact_symbol<I: ExactSymbolId>(&mut self) -> Result<I, ExecutableTemplateDecodeError> {
        I::try_from_any(self.symbol()?).ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn callable_definition(
        &mut self,
    ) -> Result<CallableDefinitionId, ExecutableTemplateDecodeError> {
        CallableDefinitionId::try_new(self.symbol()?)
            .ok_or(ExecutableTemplateDecodeError::Malformed)
    }

    fn callable_instance(&mut self) -> Result<CallableInstanceData, ExecutableTemplateDecodeError> {
        Ok(CallableInstanceData::new(
            self.callable_definition()?,
            self.substitution()?,
        ))
    }

    fn implementation_requirement(
        &mut self,
    ) -> Result<ImplementationRequirementKey, ExecutableTemplateDecodeError> {
        Ok(ImplementationRequirementKey::new(
            self.ty()?,
            self.trait_application()?,
        ))
    }

    fn trait_dispatch(&mut self) -> Result<TraitConstraintDispatch, ExecutableTemplateDecodeError> {
        match read_u32(&mut self.reader)? {
            0 => {
                let owner = GenericOwnerId::try_new(self.symbol()?)
                    .ok_or(ExecutableTemplateDecodeError::Malformed)?;

                let ordinal = SymbolOrdinal::new(read_u32(&mut self.reader)?);

                Ok(TraitConstraintDispatch::new(owner, ordinal))
            }
            1 => Ok(TraitConstraintDispatch::trait_default(
                self.implementation_requirement()?,
            )),
            _ => Err(ExecutableTemplateDecodeError::Malformed),
        }
    }

    fn frame_id(&mut self) -> Result<ProtectedAsyncFrameId, ExecutableTemplateDecodeError> {
        let digest = self
            .reader
            .read_array::<32>()
            .map_err(|_| ExecutableTemplateDecodeError::Malformed)?;

        Ok(ProtectedAsyncFrameId::new(digest))
    }

    fn block_id(&mut self) -> Result<MirBlockId, ExecutableTemplateDecodeError> {
        Ok(MirBlockId::from_slot(
            self.unit,
            read_u32(&mut self.reader)?,
        ))
    }

    fn storage_id(&mut self) -> Result<MirStorageId, ExecutableTemplateDecodeError> {
        Ok(MirStorageId::from_slot(
            self.unit,
            read_u32(&mut self.reader)?,
        ))
    }

    fn value_id(&mut self) -> Result<MirValueId, ExecutableTemplateDecodeError> {
        Ok(MirValueId::from_slot(
            self.unit,
            read_u32(&mut self.reader)?,
        ))
    }
}

fn decoded_atomic_kind(
    kind: CheckedMemoryOperationKind,
) -> Result<CheckedMemoryOperationKind, ExecutableTemplateDecodeError> {
    kind.has_valid_atomic_ordering()
        .then_some(kind)
        .ok_or(ExecutableTemplateDecodeError::Malformed)
}

fn validate_decoded_protected_memory_types(
    kind: &CheckedMemoryOperationKind,
    operands: &[bray_symbols::TypeId],
    result: Option<bray_symbols::TypeId>,
    semantics: &ImportedSemantics,
) -> Result<(), ExecutableTemplateDecodeError> {
    let uninit = bray_compiler_known::CompilerKnownDeclarationKey::try_new("Uninit")
        .ok_or(ExecutableTemplateDecodeError::Malformed)?;

    let data_pointer = bray_compiler_known::CompilerKnownDeclarationKey::try_new("DataPointer")
        .ok_or(ExecutableTemplateDecodeError::Malformed)?;

    protected_memory_types_valid(
        kind,
        operands,
        result,
        |ty, wrapper| {
            let expected = match wrapper {
                ProtectedMemoryWrapper::Uninit => &uninit,
                ProtectedMemoryWrapper::DataPointer => &data_pointer,
            };

            semantics.compiler_known_type_argument(ty, expected)
        },
        |ty, kind| semantics.borrow_target(ty, kind),
    )
    .then_some(())
    .ok_or(ExecutableTemplateDecodeError::Malformed)
}

#[derive(Clone, Copy)]
enum ProtectedMemoryWrapper {
    Uninit,
    DataPointer,
}

fn protected_memory_types_valid(
    kind: &CheckedMemoryOperationKind,
    operands: &[bray_symbols::TypeId],
    result: Option<bray_symbols::TypeId>,
    mut wrapper_argument: impl FnMut(
        bray_symbols::TypeId,
        ProtectedMemoryWrapper,
    ) -> Option<bray_symbols::TypeId>,
    mut borrow_target: impl FnMut(
        bray_symbols::TypeId,
        bray_symbols::BorrowKind,
    ) -> Option<bray_symbols::TypeId>,
) -> bool {
    use bray_bound_tree::CheckedMemoryOperationKind as Kind;
    use bray_symbols::BorrowKind;

    match *kind {
        Kind::UninitFrom { element } => {
            operands == [element]
                && result.is_some_and(|result| {
                    wrapper_argument(result, ProtectedMemoryWrapper::Uninit) == Some(element)
                })
        }
        Kind::UninitNew { element } => {
            operands.is_empty()
                && result.is_some_and(|result| {
                    wrapper_argument(result, ProtectedMemoryWrapper::Uninit) == Some(element)
                })
        }
        Kind::UninitPointer { kind, element } => {
            let [storage] = operands else {
                return false;
            };

            let borrow = address_borrow_kind(kind);

            borrow_target(*storage, borrow)
                .and_then(|storage| wrapper_argument(storage, ProtectedMemoryWrapper::Uninit))
                == Some(element)
                && result.is_some_and(|result| {
                    wrapper_argument(result, ProtectedMemoryWrapper::DataPointer) == Some(element)
                })
        }
        Kind::UninitWrite { element } => {
            let [storage, value] = operands else {
                return false;
            };

            borrow_target(*storage, BorrowKind::Mutable)
                .and_then(|storage| wrapper_argument(storage, ProtectedMemoryWrapper::Uninit))
                == Some(element)
                && *value == element
                && result.is_some_and(|result| {
                    borrow_target(result, BorrowKind::Mutable) == Some(element)
                })
        }
        Kind::UninitAssumeInitialized { element } => {
            let [storage] = operands else {
                return false;
            };

            wrapper_argument(*storage, ProtectedMemoryWrapper::Uninit) == Some(element)
                && result == Some(element)
        }
        Kind::UninitMove { element } => {
            let [storage] = operands else {
                return false;
            };

            borrow_target(*storage, BorrowKind::Mutable)
                .and_then(|storage| wrapper_argument(storage, ProtectedMemoryWrapper::Uninit))
                == Some(element)
                && result == Some(element)
        }
        Kind::BorrowFrom { kind, pointee } => {
            let [authority, pointer] = operands else {
                return false;
            };

            let borrow = address_borrow_kind(kind);

            borrow_target(*authority, borrow).is_some()
                && wrapper_argument(*pointer, ProtectedMemoryWrapper::DataPointer) == Some(pointee)
                && result.is_some_and(|result| borrow_target(result, borrow) == Some(pointee))
        }
        _ => true,
    }
}

const fn address_borrow_kind(kind: bray_bound_tree::MemoryAddressKind) -> bray_symbols::BorrowKind {
    match kind {
        bray_bound_tree::MemoryAddressKind::Shared => bray_symbols::BorrowKind::Shared,
        bray_bound_tree::MemoryAddressKind::Mutable => bray_symbols::BorrowKind::Mutable,
    }
}

fn validate_decoded_atomic_result(
    kind: &CheckedMemoryOperationKind,
    result: Option<bray_symbols::TypeId>,
    semantics: &ImportedSemantics,
) -> Result<(), ExecutableTemplateDecodeError> {
    let CheckedMemoryOperationKind::AtomicCompareExchange { value, .. } = kind else {
        return Ok(());
    };

    let result = result.ok_or(ExecutableTemplateDecodeError::Malformed)?;

    let elements = semantics
        .tuple_element_types(result)
        .ok_or(ExecutableTemplateDecodeError::Malformed)?;

    let boolean = bray_compiler_known::CompilerKnownDeclarationKey::try_new("Bool")
        .ok_or(ExecutableTemplateDecodeError::Malformed)?;

    atomic_compare_exchange_result_elements_valid(*value, &elements, |ty| {
        semantics.is_compiler_known_type(ty, &boolean)
    })
    .then_some(())
    .ok_or(ExecutableTemplateDecodeError::Malformed)
}

fn validate_decoded_nullable_query_types(
    operand_type: bray_symbols::TypeId,
    nullable_type: bray_symbols::TypeId,
    result_type: bray_symbols::TypeId,
    semantics: &ImportedSemantics,
) -> Result<(), ExecutableTemplateDecodeError> {
    let boolean = bray_compiler_known::CompilerKnownDeclarationKey::try_new("Bool")
        .ok_or(ExecutableTemplateDecodeError::Malformed)?;

    nullable_query_types_valid(
        operand_type,
        nullable_type,
        result_type,
        |ty| semantics.nullable_element_type(ty),
        |ty| semantics.is_compiler_known_type(ty, &boolean),
        |ty, kind| semantics.borrow_target(ty, kind),
    )
    .then_some(())
    .ok_or(ExecutableTemplateDecodeError::Malformed)
}

fn nullable_query_types_valid(
    operand_type: bray_symbols::TypeId,
    nullable_type: bray_symbols::TypeId,
    result_type: bray_symbols::TypeId,
    mut nullable_element: impl FnMut(bray_symbols::TypeId) -> Option<bray_symbols::TypeId>,
    is_boolean: impl FnOnce(bray_symbols::TypeId) -> bool,
    mut borrow_target: impl FnMut(
        bray_symbols::TypeId,
        bray_symbols::BorrowKind,
    ) -> Option<bray_symbols::TypeId>,
) -> bool {
    nullable_element(nullable_type).is_some()
        && is_boolean(result_type)
        && (operand_type == nullable_type
            || borrow_target(operand_type, bray_symbols::BorrowKind::Shared) == Some(nullable_type))
}

fn atomic_compare_exchange_result_elements_valid(
    value: bray_symbols::TypeId,
    elements: &[bray_symbols::TypeId],
    is_boolean: impl FnOnce(bray_symbols::TypeId) -> bool,
) -> bool {
    let [actual, boolean] = elements else {
        return false;
    };

    *actual == value && is_boolean(*boolean)
}

#[expect(
    clippy::too_many_arguments,
    reason = "package validation joins every decoded assembly contract field"
)]
fn decoded_inline_assembly_contract(
    template: bray_symbols::ConstantValueId,
    constraints: bray_symbols::ConstantValueId,
    clobbers: bray_symbols::ConstantValueId,
    features: bray_symbols::ConstantValueId,
    options: bray_symbols::ConstantValueId,
    operands: [Option<InlineAssemblyOperand>; MAX_INLINE_ASSEMBLY_OPERANDS],
    count: u8,
    template_text: &str,
    constraint_text: &str,
) -> Result<InlineAssemblyContract, ExecutableTemplateDecodeError> {
    InlineAssemblyContract::try_new(
        template,
        constraints,
        clobbers,
        features,
        options,
        operands,
        count,
        template_text,
        constraint_text,
    )
    .ok_or(ExecutableTemplateDecodeError::Malformed)
}

fn decoded_inline_assembly_types(
    contract: InlineAssemblyContract,
    inputs: &[bray_symbols::TypeId],
    outputs: &[bray_symbols::TypeId],
    labels: &[bray_symbols::TypeId],
) -> Result<(), ExecutableTemplateDecodeError> {
    contract
        .operand_types_valid(inputs, outputs, labels)
        .then_some(())
        .ok_or(ExecutableTemplateDecodeError::Malformed)
}

fn decoded_inline_assembly_value_types(
    contract: InlineAssemblyContract,
    inputs: &[bray_symbols::TypeId],
    outputs: &[bray_symbols::TypeId],
) -> Result<(), ExecutableTemplateDecodeError> {
    contract
        .value_types_valid(inputs, outputs)
        .then_some(())
        .ok_or(ExecutableTemplateDecodeError::Malformed)
}

#[cfg(test)]
mod tests {
    struct ProjectionSymbols(bray_symbols::AnySymbolId);

    impl crate::InterfaceSymbolResolver for ProjectionSymbols {
        fn resolve(
            &self,
            reference: &crate::InterfaceSymbolReference,
        ) -> Option<bray_symbols::AnySymbolId> {
            (*reference
                == crate::InterfaceSymbolReference::Local(bray_symbols::InterfaceSymbolId::new(0)))
            .then_some(self.0)
        }

        fn symbol_key(
            &self,
            _: &crate::InterfaceSymbolReference,
        ) -> Option<bray_symbols::SymbolKey> {
            None
        }
    }

    impl super::super::encoding::ExecutableTemplateEncodeContext for ProjectionSymbols {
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
        fn constant_term_id(
            &mut self,
            _: bray_symbols::ConstantTermId,
        ) -> Result<crate::InterfaceConstantTermId, ()> {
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

        fn symbol_reference(
            &mut self,
            id: bray_symbols::AnySymbolId,
        ) -> Result<crate::InterfaceSymbolReference, ()> {
            if id != self.0 {
                return Err(());
            }

            Ok(crate::InterfaceSymbolReference::Local(
                bray_symbols::InterfaceSymbolId::new(0),
            ))
        }
    }

    fn decode_projection(
        bytes: &[u8],
        symbols: &ProjectionSymbols,
    ) -> Result<bray_ir::MirProjectionKind, ExecutableTemplateDecodeError> {
        let values =
            SemanticValueStore::try_new().expect("fixture semantic value store must be valid");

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
            semantic: crate::semantic::SemanticDecodeContext::new(
                crate::InterfaceValidationLimits::default(),
            ),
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
        let dependency = values.empty_dependency_contract_template().expect("fixture contract must intern");

        let behavior = CallablePhaseBehavior::empty(dependency)
            .with_may_unwind(false)
            .with_execution_properties([ExecutionProperty::Total]);

        let entry = PredicateSemanticSummary::new(dependency);

        let phases = CallablePhaseBehaviors::synchronous(behavior)
            .with_predicates([entry], [entry])
            .with_execution_promises([CallableExecutionPromise::new([entry], [ExecutionProperty::Pure])]);

        let mut symbols = ProjectionSymbols(
            bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(7)).into(),
        );

        let bytes = super::super::encoding::encode_phases_for_test(&phases, &mut symbols)
            .expect("fixture phases must encode");

        assert_eq!(decode_with(&bytes, &symbols, &values, |decoder| decoder.phase_behaviors()), Ok(Some(phases)));
    }

    #[test]
    fn hidden_union_member_projections_round_trip_without_field_symbol_references() {
        let variant =
            bray_symbols::UnionVariantSymbolId::from_symbol_id(bray_symbols::SymbolId::new(7));

        let mut symbols = ProjectionSymbols(variant.into());

        for ordinal in [0, 3, u32::MAX] {
            let projection = bray_ir::MirProjectionKind::ActiveUnionPayloadElement {
                variant,
                ordinal: bray_symbols::SymbolOrdinal::new(ordinal),
            };

            let bytes = super::super::encoding::encode_projection_for_test(
                &projection,
                &mut symbols,
            )
            .expect(
                "fixture `super::super::encoding::encode_projection_for_test` call must succeed",
            );

            assert_eq!(decode_projection(&bytes, &symbols), Ok(projection));

            assert!(matches!(
                decode_projection(&bytes[..bytes.len() - 1], &symbols),
                Err(ExecutableTemplateDecodeError::Validation(
                    crate::InterfaceValidationError::Truncated {
                        expected_length: 4,
                        actual_length: 3,
                        ..
                    }
                ))
            ));

            let wrong_kind = ProjectionSymbols(
                bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(8))
                    .into(),
            );

            assert_eq!(
                decode_projection(&bytes, &wrong_kind),
                Err(ExecutableTemplateDecodeError::Malformed)
            );
        }
    }

    use bray_bound_tree::{
        CheckedMemoryOperationKind, InlineAssemblyOperand, InlineAssemblyOperandKind,
        MAX_INLINE_ASSEMBLY_OPERANDS, MemoryAddressKind, MemoryOrder,
    };
    use bray_symbols::{
        BorrowKind, ConstantValueData, ConstantValueKind, IntegerConstant, SemanticValueStore,
        TypeData, TypeId,
    };

    use crate::InterfaceConstantValueKind;

    use super::{
        AssemblyConstantPayload, AssemblyConstantRole, ExecutableTemplateDecodeError,
        ProtectedMemoryWrapper, assembly_constant_payload, assembly_options_valid,
        atomic_compare_exchange_result_elements_valid, decoded_atomic_kind,
        decoded_inline_assembly_contract, decoded_inline_assembly_types,
        decoded_inline_assembly_value_types, nullable_query_types_valid, protected_memory_types_valid,
    };

    #[derive(Clone, Copy)]
    struct ProtectedTypeFixture {
        element: TypeId,
        other: TypeId,
        uninit: TypeId,
        pointer: TypeId,
        shared_storage: TypeId,
        mutable_storage: TypeId,
        shared_authority: TypeId,
        mutable_authority: TypeId,
        shared_result: TypeId,
        mutable_result: TypeId,
    }

    impl ProtectedTypeFixture {
        fn valid(
            self,
            kind: CheckedMemoryOperationKind,
            operands: &[TypeId],
            result: Option<TypeId>,
        ) -> bool {
            protected_memory_types_valid(
                &kind,
                operands,
                result,
                |ty, wrapper| match (ty, wrapper) {
                    (ty, ProtectedMemoryWrapper::Uninit) if ty == self.uninit => Some(self.element),
                    (ty, ProtectedMemoryWrapper::DataPointer) if ty == self.pointer => {
                        Some(self.element)
                    }
                    _ => None,
                },
                |ty, kind| match (ty, kind) {
                    (ty, BorrowKind::Shared) if ty == self.shared_storage => Some(self.uninit),
                    (ty, BorrowKind::Mutable) if ty == self.mutable_storage => Some(self.uninit),
                    (ty, BorrowKind::Shared) if ty == self.shared_authority => Some(self.other),
                    (ty, BorrowKind::Mutable) if ty == self.mutable_authority => Some(self.other),
                    (ty, BorrowKind::Shared) if ty == self.shared_result => Some(self.element),
                    (ty, BorrowKind::Mutable) if ty == self.mutable_result => Some(self.element),
                    _ => None,
                },
            )
        }
    }

    #[test]
    fn malformed_protected_memory_shapes_are_rejected_before_mir() {
        let fixture = protected_type_fixture();
        let element = fixture.element;

        let valid = [
            (
                CheckedMemoryOperationKind::UninitNew { element },
                Vec::new(),
                Some(fixture.uninit),
            ),
            (
                CheckedMemoryOperationKind::UninitPointer {
                    kind: MemoryAddressKind::Shared,
                    element,
                },
                vec![fixture.shared_storage],
                Some(fixture.pointer),
            ),
            (
                CheckedMemoryOperationKind::UninitPointer {
                    kind: MemoryAddressKind::Mutable,
                    element,
                },
                vec![fixture.mutable_storage],
                Some(fixture.pointer),
            ),
            (
                CheckedMemoryOperationKind::UninitWrite { element },
                vec![fixture.mutable_storage, element],
                Some(fixture.mutable_result),
            ),
            (
                CheckedMemoryOperationKind::UninitAssumeInitialized { element },
                vec![fixture.uninit],
                Some(element),
            ),
            (
                CheckedMemoryOperationKind::UninitMove { element },
                vec![fixture.mutable_storage],
                Some(element),
            ),
            (
                CheckedMemoryOperationKind::BorrowFrom {
                    kind: MemoryAddressKind::Shared,
                    pointee: element,
                },
                vec![fixture.shared_authority, fixture.pointer],
                Some(fixture.shared_result),
            ),
            (
                CheckedMemoryOperationKind::BorrowFrom {
                    kind: MemoryAddressKind::Mutable,
                    pointee: element,
                },
                vec![fixture.mutable_authority, fixture.pointer],
                Some(fixture.mutable_result),
            ),
            (
                CheckedMemoryOperationKind::UninitFrom { element },
                vec![element],
                Some(fixture.uninit),
            ),
        ];

        for (kind, operands, result) in &valid {
            assert!(fixture.valid(kind.clone(), operands, *result));
        }

        let malformed = [
            (valid[0].0.clone(), Vec::new(), Some(fixture.other)),
            (
                valid[1].0.clone(),
                vec![fixture.mutable_storage],
                valid[1].2,
            ),
            (valid[2].0.clone(), vec![fixture.shared_storage], valid[2].2),
            (
                valid[3].0.clone(),
                vec![fixture.mutable_storage, fixture.other],
                valid[3].2,
            ),
            (valid[4].0.clone(), vec![fixture.other], valid[4].2),
            (valid[5].0.clone(), vec![fixture.shared_storage], valid[5].2),
            (
                valid[6].0.clone(),
                vec![fixture.mutable_authority, fixture.pointer],
                valid[6].2,
            ),
            (
                valid[7].0.clone(),
                vec![fixture.mutable_authority, fixture.pointer],
                Some(fixture.shared_result),
            ),
            (valid[8].0.clone(), vec![fixture.other], valid[8].2),
            (valid[8].0.clone(), vec![element], Some(element)),
        ];

        for (kind, operands, result) in malformed {
            assert!(!fixture.valid(kind, &operands, result));
        }
    }

    fn protected_type_fixture() -> ProtectedTypeFixture {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let intern = |data| {
            values
                .intern_type(data)
                .unwrap_or_else(|error| panic!("test protected type must intern: {error:?}"))
        };

        let element = intern(TypeData::Error);
        let other = intern(TypeData::tuple([]));
        let uninit = intern(TypeData::tuple([element]));
        let pointer = intern(TypeData::Nullable(element));

        let shared_storage = intern(TypeData::Borrow {
            kind: BorrowKind::Shared,
            target: uninit,
        });

        let mutable_storage = intern(TypeData::Borrow {
            kind: BorrowKind::Mutable,
            target: uninit,
        });

        let shared_authority = intern(TypeData::Borrow {
            kind: BorrowKind::Shared,
            target: other,
        });

        let mutable_authority = intern(TypeData::Borrow {
            kind: BorrowKind::Mutable,
            target: other,
        });

        let shared_result = intern(TypeData::Borrow {
            kind: BorrowKind::Shared,
            target: element,
        });

        let mutable_result = intern(TypeData::Borrow {
            kind: BorrowKind::Mutable,
            target: element,
        });

        ProtectedTypeFixture {
            element,
            other,
            uninit,
            pointer,
            shared_storage,
            mutable_storage,
            shared_authority,
            mutable_authority,
            shared_result,
            mutable_result,
        }
    }

    #[test]
    fn malformed_atomic_orderings_are_rejected_before_mir() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let value = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test atomic type must intern: {error:?}"));

        for kind in [
            CheckedMemoryOperationKind::AtomicLoad {
                value,
                order: MemoryOrder::Release,
            },
            CheckedMemoryOperationKind::AtomicStore {
                value,
                order: MemoryOrder::Acquire,
            },
            CheckedMemoryOperationKind::AtomicCompareExchange {
                value,
                weak: false,
                success: MemoryOrder::Relaxed,
                failure: MemoryOrder::Acquire,
            },
            CheckedMemoryOperationKind::AtomicWait {
                value,
                order: MemoryOrder::AcquireRelease,
            },
        ] {
            assert_eq!(
                decoded_atomic_kind(kind),
                Err(ExecutableTemplateDecodeError::Malformed)
            );
        }

        assert_eq!(
            decoded_atomic_kind(CheckedMemoryOperationKind::AtomicLoad {
                value,
                order: MemoryOrder::Acquire,
            }),
            Ok(CheckedMemoryOperationKind::AtomicLoad {
                value,
                order: MemoryOrder::Acquire,
            })
        );
    }

    #[test]
    fn imported_atomic_compare_exchange_requires_exact_value_boolean_result_tuple() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let value = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test atomic value type must intern: {error:?}"));

        let boolean = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test Boolean marker type must intern: {error:?}"));

        let other = values
            .intern_type(TypeData::tuple([value]))
            .unwrap_or_else(|error| panic!("test mismatched type must intern: {error:?}"));

        let is_boolean = |candidate| candidate == boolean;

        assert!(atomic_compare_exchange_result_elements_valid(
            value,
            &[value, boolean],
            is_boolean,
        ));

        assert!(!atomic_compare_exchange_result_elements_valid(
            value,
            &[other, boolean],
            is_boolean,
        ));

        assert!(!atomic_compare_exchange_result_elements_valid(
            value,
            &[value, other],
            is_boolean,
        ));

        assert!(!atomic_compare_exchange_result_elements_valid(
            value,
            &[value],
            is_boolean,
        ));
    }

    #[test]
    fn imported_nullable_queries_require_exact_nullable_borrow_and_boolean_types() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let element = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test nullable element must intern: {error:?}"));

        let nullable = values
            .intern_type(TypeData::Nullable(element))
            .unwrap_or_else(|error| panic!("test nullable type must intern: {error:?}"));

        let boolean = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test Boolean marker type must intern: {error:?}"));

        let other = values
            .intern_type(TypeData::tuple([element]))
            .unwrap_or_else(|error| panic!("test mismatched type must intern: {error:?}"));

        let shared = values
            .intern_type(TypeData::Borrow {
                kind: BorrowKind::Shared,
                target: nullable,
            })
            .unwrap_or_else(|error| panic!("test shared borrow must intern: {error:?}"));

        let mutable = values
            .intern_type(TypeData::Borrow {
                kind: BorrowKind::Mutable,
                target: nullable,
            })
            .unwrap_or_else(|error| panic!("test mutable borrow must intern: {error:?}"));

        let valid = |operand, nullable_type, result| {
            nullable_query_types_valid(
                operand,
                nullable_type,
                result,
                |ty| (ty == nullable).then_some(element),
                |ty| ty == boolean,
                |ty, kind| match (ty, kind) {
                    (candidate, BorrowKind::Shared) if candidate == shared => Some(nullable),
                    (candidate, BorrowKind::Mutable) if candidate == mutable => Some(nullable),
                    _ => None,
                },
            )
        };

        assert!(valid(nullable, nullable, boolean));
        assert!(valid(shared, nullable, boolean));
        assert!(!valid(mutable, nullable, boolean));
        assert!(!valid(shared, other, boolean));
        assert!(!valid(shared, nullable, other));
    }

    #[test]
    fn malformed_package_assembly_constant_roles_are_rejected_before_mir() {
        let text = InterfaceConstantValueKind::String("reg".into());
        let integer = InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(0));
        let boolean = InterfaceConstantValueKind::Boolean(false);

        assert_eq!(
            assembly_constant_payload(AssemblyConstantRole::Text, &text),
            Some(AssemblyConstantPayload::Text("reg".into()))
        );

        assert_eq!(
            assembly_constant_payload(AssemblyConstantRole::Integer, &integer),
            Some(AssemblyConstantPayload::Integer(0))
        );

        assert_eq!(
            assembly_constant_payload(AssemblyConstantRole::Text, &integer),
            None
        );

        assert_eq!(
            assembly_constant_payload(AssemblyConstantRole::Integer, &text),
            None
        );

        assert_eq!(
            assembly_constant_payload(AssemblyConstantRole::Text, &boolean),
            None
        );
    }

    #[test]
    fn malformed_package_assembly_options_are_rejected_before_mir() {
        assert!(assembly_options_valid(0, false));
        assert!(assembly_options_valid(1, true));
        assert!(!assembly_options_valid(1, false));
        assert!(!assembly_options_valid(1 << 3, true));
        assert!(!assembly_options_valid(1 << 4, true));
    }

    #[test]
    fn malformed_package_assembly_descriptors_are_rejected_before_mir() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let ty = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test assembly type must intern: {error:?}"));

        let constant = values
            .intern_constant_value(ConstantValueData::new(
                ty,
                ConstantValueKind::Boolean(false),
            ))
            .unwrap_or_else(|error| panic!("test assembly constant must intern: {error:?}"));

        let input = InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Input,
            ty,
            Some(0),
            Some(0),
            None,
            None,
            None,
            0,
            3,
        );

        let mut operands = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        operands[0] = Some(input);

        let decode = |operands, count, template, constraints| {
            decoded_inline_assembly_contract(
                constant,
                constant,
                constant,
                constant,
                constant,
                operands,
                count,
                template,
                constraints,
            )
        };

        assert!(decode(operands, 1, "use $0", "reg").is_ok());

        assert_eq!(
            decode(operands, 1, "use $1", "reg"),
            Err(ExecutableTemplateDecodeError::Malformed)
        );

        let mut reserved_register = operands;

        reserved_register[0] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Input,
            ty,
            Some(0),
            Some(0),
            None,
            None,
            None,
            0,
            1,
        ));

        assert_eq!(
            decode(reserved_register, 1, "", "m"),
            Err(ExecutableTemplateDecodeError::Malformed)
        );

        let contract = decode(operands, 1, "", "reg")
            .unwrap_or_else(|error| panic!("valid package contract must decode: {error:?}"));

        let mismatched = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("mismatched package type must intern: {error:?}"));

        assert_eq!(
            decoded_inline_assembly_types(contract, &[mismatched], &[], &[]),
            Err(ExecutableTemplateDecodeError::Malformed)
        );

        let mut mixed = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        mixed[0] = Some(input);

        mixed[1] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Memory,
            ty,
            Some(1),
            Some(1),
            None,
            None,
            None,
            4,
            1,
        ));

        mixed[2] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Immediate,
            ty,
            Some(2),
            None,
            None,
            Some(constant),
            None,
            6,
            1,
        ));

        mixed[3] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Symbol,
            ty,
            Some(3),
            None,
            None,
            None,
            None,
            8,
            1,
        ));

        mixed[4] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Label,
            ty,
            None,
            None,
            None,
            None,
            None,
            10,
            5,
        ));

        let mixed = decode(mixed, 5, "", "reg,m,i,s,label")
            .unwrap_or_else(|error| panic!("mixed package contract must decode: {error:?}"));

        assert_eq!(
            decoded_inline_assembly_types(mixed, &[ty, ty], &[], &[ty]),
            Ok(())
        );

        assert_eq!(
            decoded_inline_assembly_value_types(mixed, &[ty, ty], &[]),
            Ok(())
        );

        let mut duplicate_runtime = operands;

        duplicate_runtime[1] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Input,
            ty,
            Some(1),
            Some(0),
            None,
            None,
            None,
            4,
            3,
        ));

        assert_eq!(
            decode(duplicate_runtime, 2, "", "reg,reg"),
            Err(ExecutableTemplateDecodeError::Malformed)
        );

        let mut sparse = operands;

        sparse[0] = None;
        sparse[1] = Some(input);

        assert_eq!(
            decode(sparse, 2, "", "reg,reg"),
            Err(ExecutableTemplateDecodeError::Malformed)
        );
    }
}
