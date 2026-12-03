// rust-style: allow(module-too-large, reason = "the executable MIR wire encoder keeps one exhaustive operation and terminator mapping")

use std::hash::Hash;
use std::sync::Arc;

use bray_base::StableDigestHasher;

use bray_bound_tree::{
    BoundCallResult, BoundUnitKey, CheckedMemoryOperationKind, ConstructionInputId,
    ConstructionTarget, ConversionTarget, InlineAssemblyContract, InlineAssemblyOperandKind,
    PatternOperation, PatternProjection, SelectedConversion,
};
use bray_ir::{
    MirAggregateKind, MirBinaryOperator, MirBlockKind, MirCall, MirCallArgument, MirCallTarget,
    MirCleanupEdge, MirCleanupPhase, MirConstructionInput, MirEdge, MirHostOperation,
    MirImmediateValue, MirMemoryOperation, MirNumericConversionKind, MirOperand, MirOperationKind,
    MirPanicCause, MirPatternPredicate, MirPlace, MirProjectionKind, MirRuntimeReference,
    MirSourceAnchor, MirStorageKind, MirStoreKind, MirSwitchCase, MirTerminatorKind,
    MirTextOperation, MirTextOperationKind, MirUnaryOperator, MirUnit, MirUnitKind, MirValueOrigin,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CallableInstanceId, CallablePhaseBehaviors, ConstantTermId,
    ConstantValueId, DependencyContractTemplateId, GenericSubstitutionId, ImplementationInstanceId,
    ImplementationRequirementKey, SemanticSymbol, SemanticValue, SemanticVisitor, StaticReferenceId,
    StaticReferenceSelection, SymbolIds, TraitApplicationId, TypeId,
};

use crate::semantic::write_symbol_reference;
use crate::wire::WireEncoder;
use crate::{
    InterfaceConstantTermId, InterfaceConstantValueId, InterfaceGenericSubstitutionId,
    InterfaceImplementationInstanceId, InterfaceSymbolReference, InterfaceTraitApplicationId,
    InterfaceTypeId,
};

use super::support::{
    ExecutableTemplateReferences, FORMAT_VERSION, TemplateTable, write_bool, write_count,
    write_optional,
};

/// Maps compilation-local semantic identities into one package interface's tables.
pub trait ExecutableTemplateEncodeContext {
    /// Error reported while completing a required interface semantic record.
    type Error;

    /// Maps one semantic type.
    fn type_id(&mut self, id: TypeId) -> Result<InterfaceTypeId, Self::Error>;

    /// Maps one canonical constant value.
    fn constant_value_id(
        &mut self,
        id: ConstantValueId,
    ) -> Result<InterfaceConstantValueId, Self::Error>;

    /// Maps one open or closed constant term.
    fn constant_term_id(
        &mut self,
        id: ConstantTermId,
    ) -> Result<InterfaceConstantTermId, Self::Error>;

    /// Maps one generic substitution.
    fn substitution_id(
        &mut self,
        id: GenericSubstitutionId,
    ) -> Result<InterfaceGenericSubstitutionId, Self::Error>;

    /// Maps one applied trait.
    fn trait_application_id(
        &mut self,
        id: TraitApplicationId,
    ) -> Result<InterfaceTraitApplicationId, Self::Error>;

    /// Maps one selected implementation instance.
    fn implementation_instance_id(
        &mut self,
        id: ImplementationInstanceId,
    ) -> Result<InterfaceImplementationInstanceId, Self::Error>;

    /// Maps one portable dependency contract.
    fn dependency_contract_id(
        &mut self,
        id: DependencyContractTemplateId,
    ) -> Result<crate::InterfaceDependencyContractId, Self::Error>;

    /// Maps one declaration identity.
    fn symbol_reference(
        &mut self,
        id: AnySymbolId,
    ) -> Result<InterfaceSymbolReference, Self::Error>;

    /// Maps one source-owned nested executable unit into its artifact-local identity.
    fn nested_executable_id(
        &mut self,
        key: &BoundUnitKey,
    ) -> Result<bray_ir::MirExecutableTemplateId, Self::Error>;
}

/// Failure while encoding one checked executable template.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutableTemplateEncodeError<E> {
    /// Completing one referenced semantic record failed.
    Semantic(E),
    /// Compiler-generated product-host MIR cannot be exported as a callable template.
    InvalidUnitKind,
}

/// Encodes one checked generic MIR unit using package-interface semantic references.
pub fn encode_executable_template<C: ExecutableTemplateEncodeContext>(
    unit: &MirUnit,
    source_namespace: [u8; 32],
    context: &mut C,
) -> Result<Arc<[u8]>, ExecutableTemplateEncodeError<C::Error>> {
    encode_unit(
        unit,
        source_namespace,
        context,
        EncodingPurpose::InterfaceTemplate,
    )
}

/// Encodes complete MIR structure using caller-supplied semantic reference identities.
pub fn encode_codegen_mir<C: ExecutableTemplateEncodeContext>(
    unit: &MirUnit,
    context: &mut C,
) -> Result<Arc<[u8]>, ExecutableTemplateEncodeError<C::Error>> {
    encode_unit(unit, [0; 32], context, EncodingPurpose::CodegenContent)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum EncodingPurpose {
    InterfaceTemplate,
    CodegenContent,
}

fn encode_unit<C: ExecutableTemplateEncodeContext>(
    unit: &MirUnit,
    source_namespace: [u8; 32],
    context: &mut C,
    purpose: EncodingPurpose,
) -> Result<Arc<[u8]>, ExecutableTemplateEncodeError<C::Error>> {
    if purpose == EncodingPurpose::InterfaceTemplate
        && matches!(unit.source(), bray_ir::MirSourceOrigin::GeneratedHelper(_))
    {
        return Err(ExecutableTemplateEncodeError::InvalidUnitKind);
    }

    let mut encoder = Encoder {
        wire: WireEncoder::new(),
        context,
        purpose,
        references: Default::default(),
    };

    encoder.target(unit.target());
    encoder.unit_kind(unit.kind())?;
    encoder.wire.write_u32(unit.entry().slot());

    write_count(&mut encoder.wire, unit.blocks().len());

    for block in unit.blocks() {
        encoder.block_kind(block.kind());
        write_count(&mut encoder.wire, block.parameters().len());

        for parameter in block.parameters() {
            encoder.wire.write_u32(parameter.slot());
        }

        write_count(&mut encoder.wire, block.operations().len());

        for operation in block.operations() {
            encoder.wire.write_u32(operation.slot());
        }
    }

    write_count(&mut encoder.wire, unit.storages().len());

    for storage in unit.storages() {
        encoder.storage_kind(storage.kind())?;
        encoder.ty(storage.ty())?;
    }

    write_count(&mut encoder.wire, unit.values().len());

    for value in unit.values() {
        encoder.ty(value.ty())?;

        match value.origin() {
            MirValueOrigin::BlockParameter(block) => {
                encoder.wire.write_u32(0);
                encoder.wire.write_u32(block.slot());
            }
            MirValueOrigin::Operation(operation) => {
                encoder.wire.write_u32(1);
                encoder.wire.write_u32(operation.slot());
            }
        }
    }

    write_count(&mut encoder.wire, unit.operations().len());

    for operation in unit.operations() {
        write_optional(&mut encoder.wire, operation.result(), |wire, result| {
            wire.write_u32(result.slot());
        });

        encoder.operation(operation.kind())?;

        if matches!(operation.kind(), MirOperationKind::PanicReport(_)) {
            let source = match operation.source() {
                MirSourceAnchor::Source(origin) => {
                    let anchor = origin.source_anchor();
                    let syntax = anchor.syntax();

                    Some((
                        source_namespace,
                        SourceSpan::new(syntax.source_id(), syntax.range()),
                        anchor.source_version(),
                    ))
                }
                MirSourceAnchor::ImportedSource {
                    namespace,
                    span,
                    version,
                    ..
                } => Some((*namespace, *span, *version)),
                _ => None,
            };

            write_optional(
                &mut encoder.wire,
                source,
                |wire, (namespace, span, version)| {
                    wire.write_bytes(&namespace);
                    wire.write_u32(span.source_id().raw());
                    wire.write_u32(span.start().bytes());
                    wire.write_u32(span.end().bytes());
                    wire.write_u64(version.raw());
                },
            );
        }
    }

    for block in unit.blocks() {
        encoder.terminator(block.terminator().kind())?;
    }

    encoder.frame_descriptor(unit)?;
    encoder.cleanup_continuation(unit)?;

    // Codegen content is only hashed, so it needs no reference header.
    if purpose == EncodingPurpose::CodegenContent {
        return Ok(Arc::from(encoder.wire.into_bytes()));
    }

    // The reference header lets a consumer decode only the interface values that the body uses.
    let mut wire = WireEncoder::new();

    wire.write_u32(FORMAT_VERSION);

    ExecutableTemplateReferences {
        tables: encoder.references.map(|table| table.into_iter().collect()),
    }
    .write(&mut wire);

    wire.write_bytes(encoder.wire.bytes());

    Ok(Arc::from(wire.into_bytes()))
}

#[cfg(test)]
pub(super) fn encode_projection_for_test<C: ExecutableTemplateEncodeContext>(
    projection: &MirProjectionKind,
    context: &mut C,
) -> Result<Vec<u8>, ExecutableTemplateEncodeError<C::Error>> {
    encode_for_test(context, |encoder| encoder.projection_kind(projection))
}

#[cfg(test)]
pub(super) fn encode_phases_for_test<C: ExecutableTemplateEncodeContext>(
    phases: &CallablePhaseBehaviors,
    context: &mut C,
) -> Result<Vec<u8>, ExecutableTemplateEncodeError<C::Error>> {
    encode_for_test(context, |encoder| encoder.phase_behaviors(Some(phases)))
}

#[cfg(test)]
fn encode_for_test<C: ExecutableTemplateEncodeContext>(
    context: &mut C,
    encode: impl FnOnce(&mut Encoder<'_, C>) -> Result<(), ExecutableTemplateEncodeError<C::Error>>,
) -> Result<Vec<u8>, ExecutableTemplateEncodeError<C::Error>> {
    let mut encoder = Encoder {
        wire: WireEncoder::new(),
        context,
        purpose: EncodingPurpose::InterfaceTemplate,
        references: Default::default(),
    };

    encode(&mut encoder)?;

    Ok(encoder.wire.into_bytes())
}

/// Encodes one validated MIR unit under its complete specialization identity.
pub fn encode_pre_specialized_mir<C: ExecutableTemplateEncodeContext>(
    key: crate::PackageImplementationSpecializationKey,
    unit: &MirUnit,
    source_namespace: [u8; 32],
    context: &mut C,
) -> Result<crate::InterfacePreSpecializedMir, ExecutableTemplateEncodeError<C::Error>> {
    let payload = encode_executable_template(unit, source_namespace, context)?;

    Ok(
        crate::InterfacePreSpecializedMir::new(key, crate::CURRENT_MIR_SCHEMA_REVISION, payload)
            .unwrap_or_else(|| unreachable!("the executable MIR codec always emits a header")),
    )
}

struct Encoder<'context, C> {
    wire: WireEncoder,
    context: &'context mut C,
    purpose: EncodingPurpose,
    references: [std::collections::BTreeSet<u32>; TemplateTable::COUNT],
}

/// Writes semantic values with this template's references to interface records.
///
/// The values inside a template name callables and statics only through dependency contracts.
impl<C: ExecutableTemplateEncodeContext> SemanticVisitor<SymbolIds> for Encoder<'_, C> {
    type Error = ExecutableTemplateEncodeError<C::Error>;

    fn variant(&mut self, tag: u32) -> Result<(), Self::Error> {
        self.word(tag)
    }

    fn word(&mut self, value: u32) -> Result<(), Self::Error> {
        self.wire.write_u32(value);

        Ok(())
    }

    fn count(&mut self, count: usize) -> Result<(), Self::Error> {
        write_count(&mut self.wire, count);

        Ok(())
    }

    fn ty(&mut self, id: &TypeId) -> Result<(), Self::Error> {
        self.ty(*id)
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<(), Self::Error> {
        self.constant_term(*id)
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<(), Self::Error> {
        self.substitution(*id)
    }

    fn trait_application(&mut self, id: &TraitApplicationId) -> Result<(), Self::Error> {
        self.trait_application(*id)
    }

    fn dependency_contract(&mut self, id: &DependencyContractTemplateId) -> Result<(), Self::Error> {
        let id = Self::semantic(self.context.dependency_contract_id(*id))?;

        self.references[TemplateTable::DependencyContract.index()].insert(id.raw());

        self.word(id.raw())
    }

    fn callable_instance(&mut self, id: &CallableInstanceId) -> Result<(), Self::Error> {
        unreachable!("template values do not name {id:?}")
    }

    fn implementation_instance(&mut self, id: &ImplementationInstanceId) -> Result<(), Self::Error> {
        self.implementation(*id)
    }

    fn implementation_requirement(&mut self, id: &ImplementationRequirementKey) -> Result<(), Self::Error> {
        self.ty(id.subject())?;

        self.trait_application(id.trait_application())
    }

    fn symbol<S: SemanticSymbol>(&mut self, id: &S) -> Result<(), Self::Error> {
        self.symbol(id.symbol())
    }

    fn static_reference(&mut self, id: &StaticReferenceId) -> Result<(), Self::Error> {
        unreachable!("template values do not name {id:?}")
    }

    fn static_selection(&mut self, selection: &StaticReferenceSelection) -> Result<(), Self::Error> {
        unreachable!("template values do not name {selection:?}")
    }
}

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    fn target(&mut self, target: &bray_ir::MirTargetContract) {
        self.wire.write_bytes(&target.compatibility_digest());
    }

    fn semantic<T>(
        result: Result<T, C::Error>,
    ) -> Result<T, ExecutableTemplateEncodeError<C::Error>> {
        result.map_err(ExecutableTemplateEncodeError::Semantic)
    }

    fn ty(&mut self, id: TypeId) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.type_id(id))?;

        self.references[TemplateTable::Type.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    fn constant_value(
        &mut self,
        id: ConstantValueId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.constant_value_id(id))?;

        self.references[TemplateTable::ConstantValue.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    fn constant_term(
        &mut self,
        id: ConstantTermId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.constant_term_id(id))?;

        self.references[TemplateTable::ConstantTerm.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    fn substitution(
        &mut self,
        id: GenericSubstitutionId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.substitution_id(id))?;

        self.references[TemplateTable::Substitution.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    fn trait_application(
        &mut self,
        id: TraitApplicationId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.trait_application_id(id))?;

        self.references[TemplateTable::TraitApplication.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    fn trait_dispatch(
        &mut self,
        dispatch: bray_symbols::TraitConstraintDispatch,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match dispatch {
            bray_symbols::TraitConstraintDispatch::Constraint { owner, ordinal } => {
                self.wire.write_u32(0);
                self.symbol(owner.symbol())?;
                self.wire.write_u32(ordinal.raw());
            }
            bray_symbols::TraitConstraintDispatch::TraitDefault(requirement) => {
                self.wire.write_u32(1);
                self.implementation_requirement(requirement)?;
            }
        }

        Ok(())
    }

    fn implementation(
        &mut self,
        id: ImplementationInstanceId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let id = Self::semantic(self.context.implementation_instance_id(id))?;

        self.references[TemplateTable::ImplementationInstance.index()].insert(id.raw());
        self.wire.write_u32(id.raw());

        Ok(())
    }

    fn symbol(&mut self, id: AnySymbolId) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let reference = Self::semantic(self.context.symbol_reference(id))?;

        write_symbol_reference(&mut self.wire, &reference);

        Ok(())
    }

    fn unit_kind(
        &mut self,
        kind: &MirUnitKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match kind {
            MirUnitKind::Synchronous => self.wire.write_u32(0),
            MirUnitKind::ProtectedAsyncFrame(frame) => {
                self.wire.write_u32(1);
                self.wire.write_bytes(&frame.digest());
            }
            MirUnitKind::ExecutableHost(_) if self.purpose == EncodingPurpose::CodegenContent => {
                self.wire.write_u32(2);
            }
            MirUnitKind::ExecutableHost(_) => {
                return Err(ExecutableTemplateEncodeError::InvalidUnitKind);
            }
        }

        Ok(())
    }

    fn block_kind(&mut self, kind: MirBlockKind) {
        self.wire.write_u32(match kind {
            MirBlockKind::Ordinary => 0,
            MirBlockKind::CleanupBroadcast => 1,
            MirBlockKind::LifecycleResolution => 2,
        });
    }

    fn storage_kind(
        &mut self,
        kind: &MirStorageKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let (tag, ordinal) = match kind {
            MirStorageKind::Parameter(ordinal) => (0, Some(*ordinal)),
            MirStorageKind::BorrowedParameter(ordinal) => (10, Some(*ordinal)),
            MirStorageKind::Local => (1, None),
            MirStorageKind::Temporary => (2, None),
            MirStorageKind::BroadcastLocal => (11, None),
            MirStorageKind::FrameCompletion => (12, None),
            MirStorageKind::Return => (3, None),
            MirStorageKind::InactiveFrame => (4, None),
            MirStorageKind::CurrentFrame => (5, None),
            MirStorageKind::CurrentTask => (6, None),
            MirStorageKind::ChildTask => (7, None),
            MirStorageKind::Static(_) => (8, None),
            MirStorageKind::NativeStatic(_) => (9, None),
        };

        self.wire.write_u32(tag);

        if let Some(ordinal) = ordinal {
            self.wire.write_u32(ordinal);
        }

        if let MirStorageKind::Static(reference) | MirStorageKind::NativeStatic(reference) = kind {
            self.symbol(reference.template().declaration().into())?;
            self.substitution(reference.substitution())?;

            if self.purpose == EncodingPurpose::CodegenContent {
                let mut target_identity = StableDigestHasher::new();

                reference.target().hash(&mut target_identity);

                self.wire.write_bytes(&target_identity.finalize());
            }

            let witnesses: &[ImplementationInstanceId] = match &reference {
                bray_symbols::StaticReferenceSelection::Open {
                    selected_witnesses, ..
                } => selected_witnesses,
                bray_symbols::StaticReferenceSelection::Closed(instance) => {
                    instance.selected_witnesses()
                }
            };

            write_count(&mut self.wire, witnesses.len());

            for witness in witnesses {
                self.implementation(*witness)?;
            }
        }

        Ok(())
    }

    fn operation(
        &mut self,
        operation: &MirOperationKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match operation {
            MirOperationKind::TakeIncomingReport {
                destination,
                normal_report,
            } if self.purpose == EncodingPurpose::CodegenContent => {
                self.wire.write_u32(31);
                self.place(destination)?;
                self.optional_operand(normal_report.as_ref())?;
            }
            MirOperationKind::TakeIncomingReport { .. } => {
                return Err(ExecutableTemplateEncodeError::InvalidUnitKind);
            }
            MirOperationKind::SuppressReport {
                report,
                incident,
                runtime,
            } => {
                self.wire.write_u32(32);
                self.place(report)?;
                self.place(incident)?;
                self.runtime_reference(*runtime);
            }
            MirOperationKind::AnonymousCallable(reference) => {
                self.wire.write_u32(20);

                match reference {
                    bray_ir::MirAnonymousCallableReference::Bound(unit) => {
                        if self.purpose == EncodingPurpose::CodegenContent {
                            self.wire.write_u32(0);
                        }

                        let identity = Self::semantic(self.context.nested_executable_id(unit))?;

                        self.wire.write_u32(identity.raw());
                    }
                    bray_ir::MirAnonymousCallableReference::Imported(key)
                        if self.purpose == EncodingPurpose::CodegenContent =>
                    {
                        self.wire.write_u32(1);
                        self.symbol(key.owner())?;
                        self.wire.write_u32(key.template().raw());

                        let mut role = StableDigestHasher::new();

                        key.platform_service().hash(&mut role);
                        self.wire.write_bytes(&role.finalize());
                    }
                    bray_ir::MirAnonymousCallableReference::Imported(_) => {
                        return Err(ExecutableTemplateEncodeError::InvalidUnitKind);
                    }
                }
            }
            MirOperationKind::DeclaredCallable(callable) => {
                self.wire.write_u32(19);
                self.callable_instance(callable.instance())?;
                self.callable_abi(callable.abi());
            }
            MirOperationKind::Store {
                kind,
                destination,
                value,
            } => {
                self.wire.write_u32(1);
                self.store_kind(*kind);
                self.place(destination)?;
                self.operand(value)?;
            }
            MirOperationKind::TraitView { operand, entries } => {
                self.wire.write_u32(29);
                self.operand(operand)?;
                write_count(&mut self.wire, entries.len());

                for entry in entries.iter() {
                    write_bool(&mut self.wire, entry.is_some());

                    if let Some(entry) = entry {
                        self.wire
                            .write_u32(u32::from(entry.default_provider().is_some()));

                        self.callable_selection(entry.callable())?;

                        if let bray_ir::MirTraitViewEntry::DefaultValue { provider, .. } = entry {
                            self.symbol((*provider).into())?;
                        }
                    }
                }
            }
            MirOperationKind::TraitViewMethod { operand, slot } => {
                self.wire.write_u32(30);
                self.operand(operand)?;
                self.wire.write_u32(slot.raw());
            }
            MirOperationKind::Borrow { kind, place } => {
                self.wire.write_u32(2);
                self.borrow_kind(*kind);
                self.place(place)?;
            }
            MirOperationKind::Unary { operator, operand } => {
                self.wire.write_u32(3);
                self.unary_operator(*operator);
                self.operand(operand)?;
            }
            MirOperationKind::Binary {
                operator,
                left,
                right,
            } => {
                self.wire.write_u32(4);
                self.binary_operator(*operator);
                self.operand(left)?;
                self.operand(right)?;
            }
            MirOperationKind::Aggregate(aggregate) => {
                self.wire.write_u32(5);
                self.aggregate_kind(aggregate.kind());
                self.operands(aggregate.operands())?;
            }
            MirOperationKind::Construct(construction) => {
                self.wire.write_u32(6);
                self.construction_target(construction.target())?;
                write_count(&mut self.wire, construction.inputs().len());

                for input in construction.inputs() {
                    self.construction_input(input)?;
                }
            }
            MirOperationKind::Convert {
                operand,
                conversion,
            } => {
                self.wire.write_u32(7);
                self.operand(operand)?;
                self.conversion(conversion)?;
            }
            MirOperationKind::NumericConversion { kind, operand } => {
                self.wire.write_u32(8);
                self.numeric_conversion_kind(*kind);
                self.operand(operand)?;
            }
            MirOperationKind::PatternProjection {
                subject,
                projection,
                operation,
            } => {
                self.wire.write_u32(9);
                self.operand(subject)?;
                self.pattern_projection(*projection)?;
                self.pattern_operation(*operation);
            }
            MirOperationKind::Call(call) => {
                self.wire.write_u32(11);
                self.call(call)?;
            }
            MirOperationKind::Memory(operation) => {
                self.wire.write_u32(12);
                self.memory_operation(operation)?;
            }
            MirOperationKind::Text(operation) => {
                self.wire.write_u32(13);
                self.text_operation(operation)?;
            }
            MirOperationKind::PanicReport(cause) => {
                self.wire.write_u32(14);
                self.panic_cause(cause)?;
            }
            MirOperationKind::ReleaseBuffer { place, .. } => {
                self.wire.write_u32(28);
                self.place(place)?;
                self.cleanup_collection(operation.cleanup_collection())?;
            }
            MirOperationKind::Quiesce { place, .. } => {
                self.wire.write_u32(25);
                self.place(place)?;
                self.cleanup_collection(operation.cleanup_collection())?;
            }
            MirOperationKind::Destroy {
                place, abandoned, ..
            } => {
                self.wire.write_u32(16);
                self.place(place)?;
                self.optional_operand(abandoned.as_ref())?;
                self.cleanup_collection(operation.cleanup_collection())?;
            }
            MirOperationKind::Cleanup { phase, place, .. } => {
                self.wire.write_u32(17);
                self.cleanup_phase(*phase);
                self.place(place)?;
                self.cleanup_collection(operation.cleanup_collection())?;
            }
            MirOperationKind::Async(operation) => {
                self.wire.write_u32(18);
                self.async_operation(operation)?;
            }
            MirOperationKind::NullableQuery(query) => {
                self.wire.write_u32(21);

                self.wire.write_u32(match query.kind() {
                    bray_ir::MirNullableQueryKind::IsPresent => 0,
                    bray_ir::MirNullableQueryKind::IsAbsent => 1,
                });

                self.operand(query.operand())?;
                self.ty(query.operand_type())?;
                self.ty(query.nullable_type())?;
                self.ty(query.result_type())?;
            }
            MirOperationKind::AdmitOutgoing { owner, runtime }
            | MirOperationKind::DischargeOutgoing { owner, runtime } => {
                self.wire.write_u32(
                    if matches!(operation, MirOperationKind::AdmitOutgoing { .. }) {
                        22
                    } else {
                        23
                    },
                );

                self.outgoing_owner(owner)?;
                self.runtime_reference(*runtime);
            }
            MirOperationKind::Host(operation)
                if self.purpose == EncodingPurpose::CodegenContent =>
            {
                self.wire.write_u32(24);
                self.host_operation(operation)?;
            }
            MirOperationKind::Host(_) => {
                return Err(ExecutableTemplateEncodeError::InvalidUnitKind);
            }
        }

        Ok(())
    }

    fn host_operation(
        &mut self,
        operation: &MirHostOperation,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match operation {
            MirHostOperation::InitializeRuntime { runtime } => {
                self.wire.write_u32(8);
                self.runtime_reference(*runtime);
            }
            MirHostOperation::MaterializeStatic { place } => {
                self.wire.write_u32(0);
                self.place(place)?;
            }
            MirHostOperation::SelectTestEntry { entry, runtime } => {
                self.wire.write_u32(1);
                self.wire.write_u32(entry.slot());
                self.runtime_reference(*runtime);
            }
            MirHostOperation::ExecuteRoot {
                entry,
                root,
                execution,
                runtime,
            } => {
                self.wire.write_u32(2);
                self.wire.write_u32(entry.slot());

                let mut identity = StableDigestHasher::new();

                root.hash(&mut identity);
                execution.hash(&mut identity);
                self.wire.write_bytes(&identity.finalize());
                self.runtime_reference(*runtime);
            }
            MirHostOperation::ObserveRootTerminal { entry, runtime } => {
                self.wire.write_u32(3);
                self.wire.write_u32(entry.slot());
                self.runtime_reference(*runtime);
            }
            MirHostOperation::ResolveRootTerminal {
                entry,
                error,
                completion,
                panic,
                entry_failure,
            } => {
                self.wire.write_u32(4);
                self.wire.write_u32(entry.slot());
                write_bool(&mut self.wire, error.is_some());

                if let Some(error) = error {
                    self.ty(*error)?;
                }

                self.runtime_reference(*completion);
                self.runtime_reference(*panic);
                self.runtime_reference(*entry_failure);
            }
            MirHostOperation::BeginProductEntry => self.wire.write_u32(9),
            MirHostOperation::BeginStaticCleanup => self.wire.write_u32(5),
            MirHostOperation::ReportCleanupIncidents { runtime } => {
                self.wire.write_u32(6);
                self.runtime_reference(*runtime);
            }
            MirHostOperation::StructuredShutdown { execution, runtime } => {
                self.wire.write_u32(7);
                self.wire.write_u32(u32::from(execution.is_some()));

                if let Some(execution) = execution {
                    self.runtime_reference(*execution);
                }

                self.runtime_reference(*runtime);
            }
        }

        Ok(())
    }

    fn operand(
        &mut self,
        operand: &MirOperand,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match operand {
            MirOperand::Value(value) => {
                self.wire.write_u32(0);
                self.wire.write_u32(value.slot());
            }
            MirOperand::Constant { value, ty } => {
                self.wire.write_u32(1);
                self.constant_value(*value)?;
                self.ty(*ty)?;
            }
            MirOperand::ConstantTerm { term, ty } => {
                self.wire.write_u32(5);
                self.constant_term(*term)?;
                self.ty(*ty)?;
            }
            MirOperand::Immediate { value, ty } => {
                self.wire.write_u32(2);
                self.immediate(*value);
                self.ty(*ty)?;
            }
            MirOperand::Copy(place) => {
                self.wire.write_u32(3);
                self.place(place)?;
            }
            MirOperand::Move(place) => {
                self.wire.write_u32(4);
                self.place(place)?;
            }
        }

        Ok(())
    }

    fn operands(
        &mut self,
        operands: &[MirOperand],
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        write_count(&mut self.wire, operands.len());

        for operand in operands {
            self.operand(operand)?;
        }

        Ok(())
    }

    fn place(&mut self, place: &MirPlace) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.wire.write_u32(place.storage().slot());
        self.ty(place.ty())?;
        write_count(&mut self.wire, place.projections().len());

        for projection in place.projections() {
            self.projection_kind(projection.kind())?;
            self.ty(projection.source_type())?;
            self.ty(projection.result_type())?;
        }

        Ok(())
    }

    fn projection_kind(
        &mut self,
        projection: &MirProjectionKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match projection {
            MirProjectionKind::Dereference => self.wire.write_u32(0),
            MirProjectionKind::Field(field) => {
                self.wire.write_u32(1);

                self.symbol(match field {
                    bray_ir::MirFieldReference::Struct(field) => (*field).into(),
                    bray_ir::MirFieldReference::UnionPayload(field) => (*field).into(),
                })?;
            }
            MirProjectionKind::TupleField(ordinal) => {
                self.wire.write_u32(2);
                self.wire.write_u32(*ordinal);
            }
            MirProjectionKind::ElementFromStart(ordinal) => {
                self.wire.write_u32(3);
                self.wire.write_u32(*ordinal);
            }
            MirProjectionKind::ElementFromEnd(ordinal) => {
                self.wire.write_u32(4);
                self.wire.write_u32(*ordinal);
            }
            MirProjectionKind::Index(index) => {
                self.wire.write_u32(5);
                self.operand(index)?;
            }
            MirProjectionKind::Slice { start, end } => {
                self.wire.write_u32(6);
                self.optional_operand(start.as_ref())?;
                self.optional_operand(end.as_ref())?;
            }
            MirProjectionKind::Variant(variant) => {
                self.wire.write_u32(7);
                self.symbol((*variant).into())?;
            }
            MirProjectionKind::ActiveUnionPayloadField { variant, field } => {
                self.wire.write_u32(8);
                self.symbol((*variant).into())?;
                self.symbol((*field).into())?;
            }
            MirProjectionKind::NullableValue => self.wire.write_u32(9),
            MirProjectionKind::OwnedStorage => self.wire.write_u32(10),
            MirProjectionKind::ActiveUnionPayloadElement { variant, ordinal } => {
                self.wire.write_u32(11);
                self.symbol((*variant).into())?;
                self.wire.write_u32(ordinal.raw());
            }
        }

        Ok(())
    }

    fn cleanup_collection(
        &mut self,
        collection: Option<&bray_ir::MirCleanupCollection>,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        write_bool(&mut self.wire, collection.is_some());

        if let Some(collection) = collection {
            for place in collection.places() {
                self.place(place)?;
            }

            write_bool(&mut self.wire, collection.retention().is_some());

            if let Some(retention) = collection.retention() {
                self.frame_retention(retention);
            }
        }

        Ok(())
    }

    fn optional_operand(
        &mut self,
        operand: Option<&MirOperand>,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match operand {
            Some(operand) => {
                self.wire.write_u32(1);
                self.operand(operand)?;
            }
            None => self.wire.write_u32(0),
        }

        Ok(())
    }

    fn outgoing_owner(
        &mut self,
        owner: &bray_ir::MirOutgoingOwner,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match owner {
            bray_ir::MirOutgoingOwner::FrameFactory(callee) => {
                self.wire.write_u32(2);
                self.operand(callee)?;
            }
            bray_ir::MirOutgoingOwner::Value(ty) => {
                self.wire.write_u32(0);
                self.ty(*ty)?;
            }
            bray_ir::MirOutgoingOwner::Invocation { selection, result } => {
                self.wire.write_u32(1);
                self.callable_selection(selection)?;
                self.call_result(*result)?;
            }
        }

        Ok(())
    }

    fn call(&mut self, call: &MirCall) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        write_bool(&mut self.wire, call.is_cleanup());

        self.wire
            .write_u32(crate::tag::WireTag::to_wire(call.invocation()));

        match call.target() {
            MirCallTarget::Lifecycle { role, ty } => {
                self.wire.write_u32(5);

                self.wire.write_u32(match role {
                    bray_ir::MirGeneratedLifecycleRole::Quiesce => 0,
                    bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer => 2,
                    bray_ir::MirGeneratedLifecycleRole::Destroy(
                        bray_ir::MirDestructionDisposition::Dynamic,
                    ) => 1,
                    _ => panic!(
                        "admitted cleanup factories select quiescence or dynamic destruction"
                    ),
                });

                self.ty(*ty)?;
            }
            MirCallTarget::Direct(reference) => {
                self.wire.write_u32(0);
                self.callable_instance(reference.instance())?;
                self.callable_abi(reference.abi());
            }
            MirCallTarget::Indirect { callee, abi } => {
                self.wire.write_u32(1);
                self.operand(callee)?;
                self.callable_abi(*abi);
            }
            MirCallTarget::Runtime(reference) => {
                self.wire.write_u32(2);
                self.runtime_reference(*reference);
            }
            MirCallTarget::Predicate(reference) => {
                self.wire.write_u32(4);

                match reference {
                    bray_ir::MirPredicateReference::Clause { callable, ordinal } => {
                        self.wire.write_u32(0);
                        self.callable_instance(callable.instance())?;
                        self.callable_abi(callable.abi());
                        self.wire.write_u32(ordinal.raw());
                    }
                    bray_ir::MirPredicateReference::Predicate(predicate) => {
                        self.wire.write_u32(1);
                        self.symbol(predicate.definition().into_any())?;
                        self.substitution(predicate.substitution())?;
                    }
                    bray_ir::MirPredicateReference::Condition {
                        condition,
                        input_types,
                    } => {
                        self.wire.write_u32(2);
                        self.constant_term(*condition)?;
                        write_count(&mut self.wire, input_types.len());

                        for ty in input_types.iter() {
                            self.ty(*ty)?;
                        }
                    }
                }
            }
            MirCallTarget::DefaultValue { owner, provider } => {
                self.wire.write_u32(3);

                match owner {
                    bray_ir::MirDefaultOwner::Callable(callable) => {
                        self.wire.write_u32(0);
                        self.callable_selection(callable)?;
                    }
                    bray_ir::MirDefaultOwner::Type { target, ty } => {
                        self.wire.write_u32(1);
                        self.construction_target(*target)?;
                        self.ty(*ty)?;
                    }
                }

                self.symbol(provider.symbol())?;
            }
        }

        self.call_result(call.result())?;
        write_count(&mut self.wire, call.arguments().len());

        for argument in call.arguments() {
            self.call_argument(argument)?;
        }

        self.phase_behaviors(call.phase_behaviors())?;

        write_count(&mut self.wire, call.dispatch_witnesses().len());

        for witness in call.dispatch_witnesses() {
            self.implementation(*witness)?;
        }

        match call.trait_dispatch() {
            Some(dispatch) => {
                self.wire.write_u32(1);
                self.trait_dispatch(dispatch)?;
            }
            None => self.wire.write_u32(0),
        }

        self.call_intrinsic(call.intrinsic())?;

        write_count(&mut self.wire, call.witnesses().len());

        for witness in call.witnesses() {
            self.implementation_requirement(witness.requirement())?;
            self.implementation(witness.witness())?;
        }

        Ok(())
    }

    fn call_intrinsic(
        &mut self,
        intrinsic: Option<bray_ir::MirCallIntrinsic>,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match intrinsic {
            Some(bray_ir::MirCallIntrinsic::Unary(operator)) => {
                self.wire.write_u32(1);
                self.unary_operator(operator);
            }
            Some(bray_ir::MirCallIntrinsic::Binary(operator)) => {
                self.wire.write_u32(2);
                self.binary_operator(operator);
            }
            Some(bray_ir::MirCallIntrinsic::Comparison {
                less,
                equal,
                greater,
            }) => {
                self.wire.write_u32(4);
                self.symbol(less.into())?;
                self.symbol(equal.into())?;
                self.symbol(greater.into())?;
            }
            Some(bray_ir::MirCallIntrinsic::Conversion(target)) => {
                self.wire.write_u32(3);
                self.ty(target)?;
            }
            None => self.wire.write_u32(0),
        }

        Ok(())
    }

    fn callable_selection(
        &mut self,
        selection: &bray_ir::MirCallableSelection,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.callable_instance(selection.reference().instance())?;
        self.callable_abi(selection.reference().abi());

        match selection.trait_dispatch() {
            Some(dispatch) => {
                self.wire.write_u32(1);
                self.trait_dispatch(dispatch)?;
            }
            None => self.wire.write_u32(0),
        }

        self.call_intrinsic(selection.intrinsic())?;
        write_count(&mut self.wire, selection.witnesses().len());

        for witness in selection.witnesses() {
            self.implementation(*witness)?;
        }

        Ok(())
    }

    fn phase_behaviors(
        &mut self,
        behaviors: Option<&CallablePhaseBehaviors>,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let Some(behaviors) = behaviors else {
            self.wire.write_u32(0);

            return Ok(());
        };

        self.wire.write_u32(1);

        behaviors.visit(self)
    }

    fn callable_instance(
        &mut self,
        instance: CallableInstanceData,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.symbol(instance.definition().symbol())?;

        self.substitution(instance.substitution())
    }

    fn call_result(
        &mut self,
        result: BoundCallResult,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match result {
            BoundCallResult::Immediate(ty) => {
                self.wire.write_u32(0);
                self.ty(ty)?;
            }
            BoundCallResult::LazyFuture(future) => {
                self.wire.write_u32(1);
                self.ty(future.completion_type())?;
                self.ty(future.future_type())?;
            }
        }

        Ok(())
    }

    fn call_argument(
        &mut self,
        argument: &MirCallArgument,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match argument {
            MirCallArgument::Receiver { parameter, value } => {
                self.wire.write_u32(0);
                self.symbol((*parameter).into())?;
                self.operand(value)?;
            }
            MirCallArgument::Explicit {
                parameter,
                ordinal,
                value,
            } => {
                self.wire.write_u32(1);

                match parameter {
                    Some(parameter) => {
                        self.wire.write_u32(1);
                        self.symbol((*parameter).into())?;
                    }
                    None => self.wire.write_u32(0),
                }

                self.wire.write_u32(*ordinal);
                self.operand(value)?;
            }
        }

        Ok(())
    }

    fn implementation_requirement(
        &mut self,
        requirement: bray_symbols::ImplementationRequirementKey,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.ty(requirement.subject())?;

        self.trait_application(requirement.trait_application())
    }

    fn terminator(
        &mut self,
        terminator: &MirTerminatorKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match terminator {
            MirTerminatorKind::Goto(edge) => {
                self.wire.write_u32(0);
                self.edge(edge)?;
            }
            MirTerminatorKind::Branch {
                condition,
                then_edge,
                else_edge,
            } => {
                self.wire.write_u32(1);
                self.operand(condition)?;
                self.edge(then_edge)?;
                self.edge(else_edge)?;
            }
            MirTerminatorKind::PatternBranch {
                subject,
                predicate,
                matched,
                unmatched,
            } => {
                self.wire.write_u32(2);
                self.operand(subject)?;
                self.pattern_predicate(*predicate)?;
                self.edge(matched)?;
                self.edge(unmatched)?;
            }
            MirTerminatorKind::Switch {
                discriminant,
                cases,
                otherwise,
            } => {
                self.wire.write_u32(4);
                self.operand(discriminant)?;
                write_count(&mut self.wire, cases.len());

                for case in cases.iter() {
                    self.switch_case(case)?;
                }

                self.edge(otherwise)?;
            }
            MirTerminatorKind::Return { value, report } => {
                self.wire.write_u32(5);
                self.optional_operand(value.as_ref())?;
                self.optional_operand(report.as_ref())?;
            }
            MirTerminatorKind::Unreachable => self.wire.write_u32(6),
            MirTerminatorKind::Suspend {
                kind,
                payload,
                resume_state,
                resume,
                cancellation,
                registration,
                wake,
            } => {
                self.wire.write_u32(7);

                self.wire.write_u32(match kind {
                    bray_ir::MirSuspensionKind::Awaited => 0,
                    bray_ir::MirSuspensionKind::Yield => 1,
                    bray_ir::MirSuspensionKind::TaskEvent => 2,
                });

                self.optional_operand(payload.as_ref())?;
                self.wire.write_u32(resume_state.raw());
                self.edge(resume)?;
                self.cleanup_edge(cancellation)?;
                self.runtime_reference(*registration);
                self.runtime_reference(*wake);
            }
            MirTerminatorKind::ForwardRunResult { result, edges } => {
                self.wire.write_u32(8);
                self.operand(result)?;
                self.symbol(edges.completed_variant().into())?;
                self.edge(edges.completed())?;
                self.symbol(edges.panicked_variant().into())?;
                self.cleanup_edge(edges.panicked())?;
                self.symbol(edges.cancelled_variant().into())?;
                self.cleanup_edge(edges.cancelled())?;
            }
            MirTerminatorKind::BeginCleanup(edge) => {
                self.wire.write_u32(9);
                self.cleanup_edge(edge)?;
            }
            MirTerminatorKind::ContinueCleanup(edge) => {
                self.wire.write_u32(10);
                self.cleanup_edge(edge)?;
            }
            MirTerminatorKind::Panic { report, cleanup } => {
                self.wire.write_u32(11);
                self.operand(report)?;
                self.cleanup_edge(cleanup)?;
            }
            MirTerminatorKind::PropagatePanic { report, runtime } => {
                self.wire.write_u32(12);
                self.operand(report)?;
                self.runtime_reference(*runtime);
            }
            MirTerminatorKind::PropagateCancellation { report, runtime } => {
                self.wire.write_u32(13);
                self.operand(report)?;
                self.runtime_reference(*runtime);
            }
            MirTerminatorKind::CancelCurrentRun { cleanup } => {
                self.wire.write_u32(14);
                self.cleanup_edge(cleanup)?;
            }
            MirTerminatorKind::InlineAssembly(assembly) => {
                self.wire.write_u32(15);
                self.inline_assembly_contract(assembly.contract())?;
                self.operand(assembly.inputs())?;
                self.ty(assembly.inputs_type())?;
                self.ty(assembly.output_type())?;
                self.wire.write_u32(assembly.normal().slot());
                write_count(&mut self.wire, assembly.alternates().len());

                for alternate in assembly.alternates() {
                    self.wire.write_u32(alternate.slot());
                }

                self.callable_references(assembly.symbols())?;
            }
            MirTerminatorKind::RangeIterate {
                cursor,
                element_type,
                item,
                exhausted,
            } => {
                self.wire.write_u32(16);
                self.place(cursor)?;
                self.ty(*element_type)?;
                self.wire.write_u32(item.slot());
                self.edge(exhausted)?;
            }
            MirTerminatorKind::TakeCallReport { completed, report } => {
                self.wire.write_u32(18);
                self.edge(completed)?;
                self.place(report)?;
            }
            MirTerminatorKind::CheckCallOutcome {
                completed,
                panicked,
                cancelled,
                completed_report,
            } => {
                self.wire.write_u32(17);
                self.edge(completed)?;
                self.wire.write_u32(panicked.target().slot());
                self.place(panicked.report())?;
                self.wire.write_u32(cancelled.target().slot());
                self.place(cancelled.report())?;
                write_bool(&mut self.wire, completed_report.is_some());

                if let Some(report) = completed_report {
                    self.place(report)?;
                }
            }
        }

        Ok(())
    }

    fn edge(&mut self, edge: &MirEdge) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.wire.write_u32(edge.target().slot());

        self.operands(edge.arguments())
    }

    fn cleanup_edge(
        &mut self,
        edge: &MirCleanupEdge,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.cleanup_phase(edge.phase());

        self.edge(edge.edge())
    }

    fn switch_case(
        &mut self,
        case: &MirSwitchCase,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.constant_value(case.value())?;

        self.edge(case.edge())
    }

    fn cleanup_continuation(
        &mut self,
        unit: &MirUnit,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let Some(continuation) = unit.cleanup_continuation() else {
            self.wire.write_u32(0);

            return Ok(());
        };

        self.wire.write_u32(1);
        self.wire.write_u32(continuation.context().slot());
        self.place(continuation.selector())?;
        write_count(&mut self.wire, continuation.entries().len());

        for entry in continuation.entries() {
            self.wire.write_u32(entry.handoff().slot());
            self.wire.write_u32(entry.ordinary().slot());
            self.wire.write_u32(entry.abandoned().slot());
            self.wire.write_u32(u32::from(entry.is_initial()));
        }

        Ok(())
    }

    fn frame_descriptor(
        &mut self,
        unit: &MirUnit,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let Some(frame) = unit.frame_descriptor() else {
            self.wire.write_u32(0);

            return Ok(());
        };

        self.wire.write_u32(1);
        self.wire.write_bytes(&frame.frame().digest());
        self.wire.write_u16(frame.abi_version().major());
        self.wire.write_u16(frame.abi_version().minor());

        for operation in bray_runtime_interface::ProtectedFrameAbiOperation::ALL {
            let version = frame.frame_abi().operation(operation);

            self.wire.write_u16(version.major());
            self.wire.write_u16(version.minor());
        }

        self.ty(frame.result_type())?;

        match frame.completion_state() {
            Some(state) => {
                self.wire.write_u32(1);
                self.wire.write_u32(state.raw());
            }
            None => self.wire.write_u32(0),
        }

        match frame.capture_cleanup() {
            Some((quiescence, destruction)) => {
                self.wire.write_u32(1);
                self.wire.write_u32(quiescence.raw());
                self.wire.write_u32(destruction.raw());
            }
            None => self.wire.write_u32(0),
        }

        write_count(&mut self.wire, frame.states().len());

        for state in frame.states() {
            self.wire.write_u32(state.state().raw());
            self.wire.write_u32(state.entry().slot());
            self.frame_retention(state.retention());
        }

        Ok(())
    }

    fn frame_retention(&mut self, retention: &bray_ir::MirFrameRetention) {
        self.wire.write_u32(retention.broadcast().slot());

        self.wire.write_u32(retention.affinity().code());

        self.wire
            .write_u32(u32::from(retention.is_completion_cleanup()));

        for requirements in retention.operation_requirements() {
            write_count(&mut self.wire, requirements.len());

            for requirement in requirements.iter() {
                self.execution_lane(*requirement);
            }
        }

        write_count(&mut self.wire, retention.initialized_storages().len());

        for storage in retention.initialized_storages() {
            self.wire.write_u32(storage.slot());
        }
    }

    fn immediate(&mut self, value: MirImmediateValue) {
        self.wire.write_u32(match value {
            MirImmediateValue::Boolean(false) => 0,
            MirImmediateValue::Boolean(true) => 1,
            MirImmediateValue::Unit => 2,
            MirImmediateValue::NullableAbsent => 3,
            MirImmediateValue::EmptyPanicReport => 4,
        });
    }

    fn store_kind(&mut self, kind: MirStoreKind) {
        self.wire.write_u32(match kind {
            MirStoreKind::Initialize => 0,
            MirStoreKind::Assign => 1,
        });
    }

    fn borrow_kind(&mut self, kind: bray_symbols::BorrowKind) {
        self.wire.write_u32(match kind {
            bray_symbols::BorrowKind::Shared => 0,
            bray_symbols::BorrowKind::Mutable => 1,
        });
    }

    fn unary_operator(&mut self, operator: MirUnaryOperator) {
        self.wire.write_u32(match operator {
            MirUnaryOperator::Negate => 0,
            MirUnaryOperator::Not => 1,
            MirUnaryOperator::BitwiseNot => 2,
        });
    }

    fn binary_operator(&mut self, operator: MirBinaryOperator) {
        self.wire.write_u32(match operator {
            MirBinaryOperator::Add => 0,
            MirBinaryOperator::Subtract => 1,
            MirBinaryOperator::Multiply => 2,
            MirBinaryOperator::Divide => 3,
            MirBinaryOperator::Remainder => 4,
            MirBinaryOperator::Equal => 5,
            MirBinaryOperator::NotEqual => 6,
            MirBinaryOperator::LessThan => 7,
            MirBinaryOperator::LessThanOrEqual => 8,
            MirBinaryOperator::GreaterThan => 9,
            MirBinaryOperator::GreaterThanOrEqual => 10,
            MirBinaryOperator::BitwiseAnd => 11,
            MirBinaryOperator::BitwiseOr => 12,
            MirBinaryOperator::BitwiseXor => 13,
            MirBinaryOperator::ShiftLeft => 14,
            MirBinaryOperator::ShiftRight => 15,
            MirBinaryOperator::Exponentiate => 16,
            MirBinaryOperator::ComplexMultiply => 17,
            MirBinaryOperator::ComplexDivide => 18,
            MirBinaryOperator::ComplexExponentiate => 19,
            MirBinaryOperator::RealExponentiate => 20,
        });
    }

    fn aggregate_kind(&mut self, kind: MirAggregateKind) {
        self.wire.write_u32(match kind {
            MirAggregateKind::Tuple => 0,
            MirAggregateKind::Array => 1,
            MirAggregateKind::RepeatedArray => 2,
            MirAggregateKind::NullablePresent => 3,
            MirAggregateKind::Range => 4,
        });
    }

    fn numeric_conversion_kind(&mut self, kind: MirNumericConversionKind) {
        self.wire.write_u32(match kind {
            MirNumericConversionKind::Truncate => 0,
        });
    }

    fn cleanup_phase(&mut self, phase: MirCleanupPhase) {
        self.wire.write_u32(match phase {
            MirCleanupPhase::TaskCancellation => 0,
            MirCleanupPhase::LifecycleResolution => 1,
        });
    }

    fn callable_abi(&mut self, abi: bray_symbols::CallableAbi) {
        self.wire.write_u32(match abi {
            bray_symbols::CallableAbi::Bray => 0,
            bray_symbols::CallableAbi::C => 1,
            bray_symbols::CallableAbi::System => 2,
        });
    }

    fn execution_lane(&mut self, lane: bray_runtime_interface::ExecutionLaneRequirement) {
        self.wire.write_u32(match lane {
            bray_runtime_interface::ExecutionLaneRequirement::Blocking => 0,
            bray_runtime_interface::ExecutionLaneRequirement::Compute => 1,
            bray_runtime_interface::ExecutionLaneRequirement::MainThread => 2,
        });
    }

    fn runtime_reference(&mut self, reference: MirRuntimeReference) {
        let role = bray_runtime_interface::RuntimeAbiRole::ALL
            .iter()
            .position(|role| *role == reference.role())
            .and_then(|index| u32::try_from(index).ok())
            .unwrap_or_else(|| unreachable!("every runtime role has a stable ordinal"));

        self.wire.write_u32(role);
        self.wire.write_u16(reference.abi_version().major());
        self.wire.write_u16(reference.abi_version().minor());
    }

    fn pattern_predicate(
        &mut self,
        predicate: MirPatternPredicate,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match predicate {
            MirPatternPredicate::Literal(value) => {
                self.wire.write_u32(0);
                self.constant_value(value)?;
            }
            MirPatternPredicate::Constant(term) => {
                self.wire.write_u32(1);
                self.constant_term(term)?;
            }
            MirPatternPredicate::NullableAbsent => self.wire.write_u32(2),
            MirPatternPredicate::NullablePresent => self.wire.write_u32(3),
            MirPatternPredicate::ActiveUnionVariant(variant) => {
                self.wire.write_u32(4);
                self.symbol(variant.into())?;
            }
            MirPatternPredicate::ProductShape(product) => {
                self.wire.write_u32(5);
                self.symbol(product.into())?;
            }
            MirPatternPredicate::TupleShape(arity) => {
                self.wire.write_u32(6);
                self.wire.write_u32(arity);
            }
            MirPatternPredicate::ArrayShape(length) => {
                self.wire.write_u32(7);
                self.wire.write_u32(length);
            }
            MirPatternPredicate::OwnedTarget => self.wire.write_u32(8),
        }

        Ok(())
    }

    fn construction_target(
        &mut self,
        target: ConstructionTarget,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match target {
            ConstructionTarget::Struct(structure) => {
                self.wire.write_u32(0);
                self.symbol(structure.into())?;
            }
            ConstructionTarget::UnionVariant(variant) => {
                self.wire.write_u32(1);
                self.symbol(variant.into())?;
            }
            ConstructionTarget::TypeForm {
                callable,
                requirement,
                witness,
            } => {
                self.wire.write_u32(2);
                self.callable_instance(callable)?;
                self.implementation_requirement(requirement)?;
                self.implementation(witness)?;
            }
        }

        Ok(())
    }

    fn construction_input(
        &mut self,
        input: &MirConstructionInput,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.construction_input_id(input.input())?;
        self.wire.write_u32(input.ordinal());
        self.operand(input.value())?;

        Ok(())
    }

    fn construction_input_id(
        &mut self,
        input: ConstructionInputId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match input {
            ConstructionInputId::StructField(field) => {
                self.wire.write_u32(0);
                self.symbol(field.into())?;
            }
            ConstructionInputId::UnionPayloadField(field) => {
                self.wire.write_u32(1);
                self.symbol(field.into())?;
            }
            ConstructionInputId::CallableParameter(parameter) => {
                self.wire.write_u32(2);
                self.symbol(parameter.into())?;
            }
        }

        Ok(())
    }

    fn conversion(
        &mut self,
        conversion: &SelectedConversion,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.ty(conversion.source_type())?;
        self.ty(conversion.target_type())?;

        match conversion.target() {
            ConversionTarget::Identity => self.wire.write_u32(0),
            ConversionTarget::CallableContract => self.wire.write_u32(7),
            ConversionTarget::NullablePresent => self.wire.write_u32(6),
            ConversionTarget::BuiltInScalar => self.wire.write_u32(1),
            ConversionTarget::CVariadicPromotion => self.wire.write_u32(5),
            ConversionTarget::Composite(conversions) => {
                self.wire.write_u32(2);
                write_count(&mut self.wire, conversions.len());

                for conversion in conversions.iter() {
                    self.conversion(conversion)?;
                }
            }
            ConversionTarget::Trait {
                member,
                fulfillment,
                requirement,
                witness,
            } => {
                self.wire.write_u32(3);
                self.callable_instance(*member)?;
                self.callable_instance(*fulfillment)?;
                self.implementation_requirement(*requirement)?;
                self.implementation(*witness)?;
            }
            ConversionTarget::TraitConstraint {
                member,
                requirement,
                dispatch,
            } => {
                self.wire.write_u32(4);
                self.callable_instance(*member)?;
                self.implementation_requirement(*requirement)?;
                self.trait_dispatch(*dispatch)?;
            }
        }

        Ok(())
    }

    fn pattern_projection(
        &mut self,
        projection: PatternProjection,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match projection {
            PatternProjection::ProductField(field) => {
                self.wire.write_u32(0);
                self.symbol(field.into())?;
            }
            PatternProjection::TupleElement(ordinal) => {
                self.wire.write_u32(1);
                self.wire.write_u32(ordinal.raw());
            }
            PatternProjection::ActiveUnionPayloadField { variant, field } => {
                self.wire.write_u32(2);
                self.symbol(variant.into())?;
                self.symbol(field.into())?;
            }
            PatternProjection::ElementFromStart(ordinal) => {
                self.wire.write_u32(3);
                self.wire.write_u32(ordinal.raw());
            }
            PatternProjection::ElementFromEnd(ordinal) => {
                self.wire.write_u32(4);
                self.wire.write_u32(ordinal.raw());
            }
            PatternProjection::NullableValue => self.wire.write_u32(5),
            PatternProjection::OwnedTarget => self.wire.write_u32(6),
        }

        Ok(())
    }

    fn pattern_operation(&mut self, operation: PatternOperation) {
        self.wire.write_u32(match operation {
            PatternOperation::Observe => 0,
            PatternOperation::SharedBorrow => 1,
            PatternOperation::MutableBorrow => 2,
            PatternOperation::Consume => 3,
            PatternOperation::Copy => 4,
            PatternOperation::Recovered => 5,
        });
    }

    fn memory_operation(
        &mut self,
        operation: &MirMemoryOperation,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.memory_kind(operation.kind())?;
        self.operands(operation.operands())?;
        write_count(&mut self.wire, operation.operand_types().len());

        for ty in operation.operand_types() {
            self.ty(*ty)?;
        }

        match operation.result_type() {
            Some(ty) => {
                self.wire.write_u32(1);
                self.ty(ty)?;
            }
            None => self.wire.write_u32(0),
        }

        self.callable_references(operation.inline_assembly_symbols())?;

        Ok(())
    }

    // rust-style: allow(function-too-large, reason = "memory operation tags and their wire fields form one exhaustive flat protocol mapping")
    fn memory_kind(
        &mut self,
        kind: &CheckedMemoryOperationKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        use bray_bound_tree::CheckedMemoryOperationKind as Kind;

        match *kind {
            Kind::UninitFrom { element } => {
                self.wire.write_u32(59);
                self.ty(element)?;
            }
            Kind::UninitNew { element } => {
                self.wire.write_u32(48);
                self.ty(element)?;
            }
            Kind::UninitPointer { kind, element } => {
                self.wire.write_u32(49);
                self.memory_address_kind(kind);
                self.ty(element)?;
            }
            Kind::UninitWrite { element } => {
                self.wire.write_u32(50);
                self.ty(element)?;
            }
            Kind::UninitAssumeInitialized { element } => {
                self.wire.write_u32(51);
                self.ty(element)?;
            }
            Kind::UninitMove { element } => {
                self.wire.write_u32(52);
                self.ty(element)?;
            }
            Kind::BorrowFrom { kind, pointee } => {
                self.wire.write_u32(53);
                self.memory_address_kind(kind);
                self.ty(pointee)?;
            }
            Kind::Address { kind, pointee } => {
                self.wire.write_u32(0);
                self.memory_address_kind(kind);
                self.ty(pointee)?;
            }
            Kind::Null { pointee } => {
                self.wire.write_u32(1);
                self.ty(pointee)?;
            }
            Kind::IsNull { pointee } => {
                self.wire.write_u32(2);
                self.ty(pointee)?;
            }
            Kind::ByteAddress { pointee } => {
                self.wire.write_u32(60);
                self.ty(pointee)?;
            }
            Kind::Offset { unit, pointee } => {
                self.wire.write_u32(3);

                self.wire.write_u32(match unit {
                    bray_bound_tree::MemoryOffsetUnit::Element => 0,
                    bray_bound_tree::MemoryOffsetUnit::Byte => 1,
                });

                self.ty(pointee)?;
            }
            Kind::Reinterpret { source, target } => {
                self.wire.write_u32(4);
                self.ty(source)?;
                self.ty(target)?;
            }
            Kind::CallableFromPointer { callable } => {
                self.wire.write_u32(54);
                self.ty(callable)?;
            }
            Kind::PointerFromCallable { callable } => {
                self.wire.write_u32(55);
                self.ty(callable)?;
            }
            Kind::Read { pointee, kind } => {
                self.wire.write_u32(5);
                self.ty(pointee)?;

                self.wire.write_u32(match kind {
                    bray_bound_tree::MemoryReadKind::Copy => 0,
                    bray_bound_tree::MemoryReadKind::Move => 1,
                });
            }
            Kind::Write { pointee } => {
                self.wire.write_u32(6);
                self.ty(pointee)?;
            }
            Kind::Copy { pointee, kind } => {
                self.wire.write_u32(7);
                self.ty(pointee)?;

                self.wire.write_u32(match kind {
                    bray_bound_tree::MemoryCopyKind::NonOverlapping => 0,
                    bray_bound_tree::MemoryCopyKind::Overlapping => 1,
                });
            }
            Kind::LayoutQuery { ty, kind } => {
                self.wire.write_u32(8);
                self.ty(ty)?;

                self.wire.write_u32(match kind {
                    bray_bound_tree::MemoryLayoutQueryKind::Size => 0,
                    bray_bound_tree::MemoryLayoutQueryKind::Alignment => 1,
                    bray_bound_tree::MemoryLayoutQueryKind::Stride => 2,
                    bray_bound_tree::MemoryLayoutQueryKind::Layout => 3,
                    bray_bound_tree::MemoryLayoutQueryKind::Trailing => 4,
                    bray_bound_tree::MemoryLayoutQueryKind::LayoutStatus => 5,
                });
            }
            Kind::RawAllocate => self.wire.write_u32(9),
            Kind::RawBufferPush { element } => {
                self.wire.write_u32(57);
                self.ty(element)?;
            }
            Kind::RawBufferPop { element } => {
                self.wire.write_u32(58);
                self.ty(element)?;
            }
            Kind::RawBufferAllocate => self.wire.write_u32(56),
            Kind::RawDeallocate => self.wire.write_u32(10),
            Kind::Allocate => self.wire.write_u32(11),
            Kind::Deallocate => self.wire.write_u32(12),
            Kind::RawBufferCapacity => self.wire.write_u32(13),
            Kind::RawBufferInitializedCount => self.wire.write_u32(14),
            Kind::RawBufferPointer => self.wire.write_u32(15),
            Kind::RawBufferInitializedSlice => self.wire.write_u32(16),
            Kind::RawBufferInitializedSliceMut => self.wire.write_u32(17),
            Kind::RawBufferSparePointer { element } => {
                self.wire.write_u32(18);
                self.ty(element)?;
            }
            Kind::RawBufferSetInitializedCount => self.wire.write_u32(19),
            Kind::RawBufferRelease { element } => {
                self.wire.write_u32(20);
                self.ty(element)?;
            }
            Kind::RawBufferReplace { element } => {
                self.wire.write_u32(21);
                self.ty(element)?;
            }
            Kind::ByteBufferFill => self.wire.write_u32(22),
            Kind::RawBufferRelocate { element } => {
                self.wire.write_u32(23);
                self.ty(element)?;
            }
            Kind::ByteBufferRead => self.wire.write_u32(24),
            Kind::SequenceLength => self.wire.write_u32(25),
            Kind::CallbackState { state } => {
                self.wire.write_u32(26);
                self.ty(state)?;
            }
            Kind::VolatileRead {
                pointee,
                address_space,
                kind,
            } => {
                self.wire.write_u32(28);
                self.ty(pointee)?;

                self.wire.write_u32(match address_space {
                    bray_bound_tree::VolatileAddressSpace::Host => 0,
                    bray_bound_tree::VolatileAddressSpace::Device => 1,
                });

                self.wire.write_u32(match kind {
                    bray_bound_tree::MemoryReadKind::Copy => 0,
                    bray_bound_tree::MemoryReadKind::Move => 1,
                });
            }
            Kind::VolatileWrite {
                pointee,
                address_space,
            } => {
                self.wire.write_u32(29);
                self.ty(pointee)?;

                self.wire.write_u32(match address_space {
                    bray_bound_tree::VolatileAddressSpace::Host => 0,
                    bray_bound_tree::VolatileAddressSpace::Device => 1,
                });
            }
            Kind::ExposeAddress { pointee } => {
                self.wire.write_u32(30);
                self.ty(pointee)?;
            }
            Kind::FromExposedAddress { pointee } => {
                self.wire.write_u32(31);
                self.ty(pointee)?;
            }
            Kind::CompareAddress {
                pointee,
                comparison,
            } => {
                self.wire.write_u32(32);
                self.ty(pointee)?;

                self.wire.write_u32(match comparison {
                    bray_bound_tree::PointerAddressComparison::Equal => 0,
                    bray_bound_tree::PointerAddressComparison::Less => 1,
                });
            }
            Kind::Fence {
                compiler_only,
                order,
            } => {
                self.wire.write_u32(33);
                write_bool(&mut self.wire, compiler_only);
                self.wire.write_u32(order.to_u32());
            }
            Kind::CatastrophicAbort => self.wire.write_u32(34),
            Kind::DebuggerTrap => self.wire.write_u32(35),
            Kind::UnreachableTermination => self.wire.write_u32(36),
            Kind::SpinLoopHint => self.wire.write_u32(37),
            Kind::TargetFeatureEnabled { feature } => {
                self.wire.write_u32(38);
                self.constant_value(feature)?;
            }
            Kind::InlineAssembly {
                inputs,
                output,
                labels,
                ref contract,
            } => self.inline_assembly_kind(inputs, output, labels, **contract)?,
            Kind::AtomicInitialize { value } => self.atomic_value_kind(40, value)?,
            Kind::AtomicLoad { value, order } => {
                self.atomic_ordered_value_kind(41, value, order)?
            }
            Kind::AtomicStore { value, order } => {
                self.atomic_ordered_value_kind(42, value, order)?;
            }
            Kind::AtomicExchange { value, order } => {
                self.atomic_ordered_value_kind(43, value, order)?;
            }
            Kind::AtomicCompareExchange {
                value,
                weak,
                success,
                failure,
            } => self.atomic_compare_exchange_kind(value, weak, success, failure)?,
            Kind::AtomicFetch { value, kind, order } => {
                self.atomic_fetch_kind(value, kind, order)?;
            }
            Kind::AtomicWait { value, order } => {
                self.atomic_ordered_value_kind(46, value, order)?;
            }
            Kind::AtomicNotify { value, all } => self.atomic_notify_kind(value, all)?,
        }

        Ok(())
    }

    fn inline_assembly_kind(
        &mut self,
        inputs: TypeId,
        output: Option<TypeId>,
        labels: Option<TypeId>,
        contract: InlineAssemblyContract,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.wire.write_u32(39);
        self.ty(inputs)?;

        match output {
            Some(output) => {
                self.wire.write_u32(1);
                self.ty(output)?;
            }
            None => self.wire.write_u32(0),
        }

        match labels {
            Some(labels) => {
                self.wire.write_u32(1);
                self.ty(labels)?;
            }
            None => self.wire.write_u32(0),
        }

        self.inline_assembly_contract(contract)
    }

    fn atomic_value_kind(
        &mut self,
        tag: u32,
        value: TypeId,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.wire.write_u32(tag);

        self.ty(value)
    }

    fn atomic_ordered_value_kind(
        &mut self,
        tag: u32,
        value: TypeId,
        order: bray_bound_tree::MemoryOrder,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.atomic_value_kind(tag, value)?;
        self.atomic_order(order);

        Ok(())
    }

    fn atomic_compare_exchange_kind(
        &mut self,
        value: TypeId,
        weak: bool,
        success: bray_bound_tree::MemoryOrder,
        failure: bray_bound_tree::MemoryOrder,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.atomic_value_kind(44, value)?;
        write_bool(&mut self.wire, weak);
        self.atomic_order(success);
        self.atomic_order(failure);

        Ok(())
    }

    fn atomic_fetch_kind(
        &mut self,
        value: TypeId,
        kind: bray_bound_tree::AtomicFetchKind,
        order: bray_bound_tree::MemoryOrder,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.atomic_value_kind(45, value)?;

        self.wire.write_u32(match kind {
            bray_bound_tree::AtomicFetchKind::Add => 0,
            bray_bound_tree::AtomicFetchKind::Subtract => 1,
            bray_bound_tree::AtomicFetchKind::And => 2,
            bray_bound_tree::AtomicFetchKind::Or => 3,
            bray_bound_tree::AtomicFetchKind::Xor => 4,
        });

        self.atomic_order(order);

        Ok(())
    }

    fn atomic_notify_kind(
        &mut self,
        value: TypeId,
        all: bool,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.atomic_value_kind(47, value)?;
        write_bool(&mut self.wire, all);

        Ok(())
    }

    fn inline_assembly_contract(
        &mut self,
        contract: InlineAssemblyContract,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        for value in contract.constant_values() {
            self.constant_value(value)?;
        }

        let operands = contract.operands().collect::<Vec<_>>();

        write_count(&mut self.wire, operands.len());

        for operand in operands {
            self.wire.write_u32(match operand.kind() {
                InlineAssemblyOperandKind::Input => 0,
                InlineAssemblyOperandKind::LateOutput => 1,
                InlineAssemblyOperandKind::Output => 2,
                InlineAssemblyOperandKind::InOut => 3,
                InlineAssemblyOperandKind::EarlyInOut => 4,
                InlineAssemblyOperandKind::Immediate => 5,
                InlineAssemblyOperandKind::Symbol => 6,
                InlineAssemblyOperandKind::Memory => 7,
                InlineAssemblyOperandKind::Label => 8,
            });

            self.ty(operand.ty())?;
            write_optional(&mut self.wire, operand.input(), WireEncoder::write_u16);

            write_optional(
                &mut self.wire,
                operand.runtime_input(),
                WireEncoder::write_u16,
            );

            write_optional(&mut self.wire, operand.output(), WireEncoder::write_u16);

            match operand.constant() {
                Some(constant) => {
                    self.wire.write_u32(1);
                    self.constant_value(constant)?;
                }
                None => self.wire.write_u32(0),
            }

            let (start, length) = operand.constraint_range();

            self.wire.write_u16(start);
            self.wire.write_u16(length);
        }

        Ok(())
    }

    fn callable_references(
        &mut self,
        references: &[bray_ir::MirCallableReference],
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        write_count(&mut self.wire, references.len());

        for reference in references {
            self.callable_instance(reference.instance())?;
            self.callable_abi(reference.abi());
        }

        Ok(())
    }

    fn atomic_order(&mut self, order: bray_bound_tree::MemoryOrder) {
        self.wire.write_u32(order.to_u32());
    }

    fn memory_address_kind(&mut self, kind: bray_bound_tree::MemoryAddressKind) {
        self.wire.write_u32(match kind {
            bray_bound_tree::MemoryAddressKind::Shared => 0,
            bray_bound_tree::MemoryAddressKind::Mutable => 1,
        });
    }

    fn text_operation(
        &mut self,
        operation: &MirTextOperation,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.text_kind(operation.kind());
        self.operands(operation.operands())?;
        write_count(&mut self.wire, operation.operand_types().len());

        for ty in operation.operand_types() {
            self.ty(*ty)?;
        }

        match operation.result_type() {
            Some(ty) => {
                self.wire.write_u32(1);
                self.ty(ty)?;
            }
            None => self.wire.write_u32(0),
        }

        Ok(())
    }

    fn text_kind(&mut self, kind: MirTextOperationKind) {
        self.wire.write_u32(match kind {
            MirTextOperationKind::ScalarCount => 0,
            MirTextOperationKind::IsEmpty => 1,
            MirTextOperationKind::Equals => 2,
            MirTextOperationKind::ScalarAt => 3,
            MirTextOperationKind::ScalarSlice => 4,
            MirTextOperationKind::Utf8 => 5,
            MirTextOperationKind::FromUtf8 => 6,
            MirTextOperationKind::CharacterScalarValue => 7,
            MirTextOperationKind::CharacterFromScalarValue => 8,
            MirTextOperationKind::CharacterUtf8Length => 9,
            MirTextOperationKind::CharacterUtf8Byte => 10,
            MirTextOperationKind::CharacterIsAlphabetic => 11,
            MirTextOperationKind::CharacterIsNumeric => 12,
            MirTextOperationKind::CharacterIsWhitespace => 13,
            MirTextOperationKind::Release => 14,
        });
    }

    fn panic_cause(
        &mut self,
        cause: &MirPanicCause,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match cause {
            MirPanicCause::Message(message) => {
                self.wire.write_u32(0);
                self.operand(message)?;
            }
            MirPanicCause::Assertion(message) => {
                self.wire.write_u32(1);
                self.optional_operand(message.as_ref())?;
            }
            MirPanicCause::ExplicitTestFailure(message) => {
                self.wire.write_u32(2);
                self.operand(message)?;
            }
            MirPanicCause::MemoryLayoutSizeOverflow => self.wire.write_u32(3),
            MirPanicCause::MemoryLayoutUnsupportedAlignment => self.wire.write_u32(4),
        }

        Ok(())
    }

    fn async_operation(
        &mut self,
        operation: &bray_ir::MirAsyncOperation,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        use bray_ir::MirAsyncOperation as Operation;

        match operation {
            Operation::CreateFrame { frame, initializer } => {
                self.wire.write_u32(0);
                self.frame_reference(*frame);

                match initializer {
                    bray_ir::MirFrameInitializer::Callable(call) => {
                        self.wire.write_u32(0);
                        self.call(call)?;
                    }
                    bray_ir::MirFrameInitializer::TaskObservation {
                        task,
                        result,
                        variants,
                        runtime,
                        request_cancellation,
                    } => {
                        self.wire.write_u32(1);
                        self.operand(task)?;
                        self.ty(result.completion_type())?;
                        self.ty(result.future_type())?;
                        self.run_result_variants(*variants)?;
                        self.runtime_reference(*runtime);
                        write_bool(&mut self.wire, *request_cancellation);
                    }
                }
            }
            Operation::MoveInactiveFrame {
                frame,
                source,
                destination,
            } => {
                self.wire.write_u32(1);
                self.frame_reference(*frame);
                self.place(source)?;
                self.place(destination)?;
            }
            Operation::ResumeFrame {
                frame,
                state,
                storage,
                runtime,
            } => {
                self.wire.write_u32(2);
                self.wire.write_bytes(&frame.digest());
                self.wire.write_u32(state.raw());
                self.wire.write_u32(storage.slot());
                self.runtime_reference(*runtime);
            }
            Operation::ComposeAwaitedFrame {
                parent,
                child,
                resume_state,
                frame,
                composition,
            } => {
                self.wire.write_u32(3);
                self.wire.write_bytes(&parent.digest());
                self.frame_reference(*child);
                self.wire.write_u32(resume_state.raw());
                self.operand(frame)?;

                match composition {
                    bray_ir::MirFrameComposition::Completion(storage) => {
                        self.wire.write_u32(0);
                        self.wire.write_u32(storage.slot());
                    }
                    bray_ir::MirFrameComposition::Abandon => self.wire.write_u32(1),
                    bray_ir::MirFrameComposition::Quiesce => self.wire.write_u32(2),
                }
            }
            Operation::CommitAwaitedCompletion { child, completion } => {
                self.wire.write_u32(4);
                self.frame_reference(*child);

                write_optional(&mut self.wire, *completion, |wire, storage| {
                    wire.write_u32(storage.slot())
                });
            }
            Operation::StartTask {
                frame,
                value,
                allocation,
                start,
            } => {
                self.wire.write_u32(5);
                self.frame_reference(*frame);
                self.operand(value)?;
                self.runtime_reference(*allocation);
                self.runtime_reference(*start);
            }
            Operation::RequestTaskCancellation { task, runtime } => {
                self.wire.write_u32(6);
                self.place(task)?;
                self.runtime_reference(*runtime);
            }
            Operation::ObserveFrameCancellation => self.wire.write_u32(14),
            Operation::ObserveCurrentRunCancellation { runtime } => {
                self.wire.write_u32(7);
                self.runtime_reference(*runtime);
            }
            Operation::ResolveTask {
                task,
                variants,
                runtime,
            } => {
                self.wire.write_u32(8);
                self.place(task)?;
                self.run_result_variants(*variants)?;
                self.runtime_reference(*runtime);
            }
            Operation::PublishTerminalState { state, runtime } => {
                self.wire.write_u32(9);

                match state {
                    bray_ir::MirTaskTerminalState::Completed { value, report } => {
                        self.wire.write_u32(0);
                        self.operand(value)?;
                        self.optional_operand(report.as_ref())?;
                    }
                    bray_ir::MirTaskTerminalState::Cancelled(report) => {
                        self.wire.write_u32(1);
                        self.operand(report)?;
                    }
                    bray_ir::MirTaskTerminalState::Panicked(report) => {
                        self.wire.write_u32(2);
                        self.operand(report)?;
                    }
                }

                self.runtime_reference(*runtime);
            }
            Operation::BroadcastInactiveFrame { frame, runtime } => {
                self.wire.write_u32(10);
                self.operand(frame)?;
                self.runtime_reference(*runtime);
            }
            Operation::ResolveInactiveFrame { frame, runtime } => {
                self.wire.write_u32(15);
                self.operand(frame)?;
                self.runtime_reference(*runtime);
            }
            Operation::QuiesceInactiveFrame { frame, runtime } => {
                self.wire.write_u32(16);
                self.operand(frame)?;
                self.runtime_reference(*runtime);
            }
            Operation::DestroyInactiveFrame { frame, runtime } => {
                self.wire.write_u32(11);
                self.operand(frame)?;
                self.runtime_reference(*runtime);
            }
            Operation::TransferCleanupIncident {
                incident,
                report,
                producer,
                invocation,
                runtime,
            } => {
                self.wire.write_u32(12);
                self.place(incident)?;
                self.place(report)?;
                self.callable_instance(producer.instance())?;
                self.callable_abi(producer.abi());
                self.call_result(*invocation)?;
                self.runtime_reference(*runtime);
            }
            Operation::DestroyTerminalTask { task } => {
                self.wire.write_u32(13);
                self.operand(task)?;
            }
        }

        Ok(())
    }

    fn run_result_variants(
        &mut self,
        variants: bray_ir::MirRunResultVariants,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.symbol(variants.completed().into())?;
        self.symbol(variants.panicked().into())?;

        self.symbol(variants.cancelled().into())
    }

    fn frame_reference(&mut self, reference: bray_ir::MirFrameReference) {
        match reference {
            bray_ir::MirFrameReference::Known(frame) => {
                self.wire.write_u32(0);
                self.wire.write_bytes(&frame.digest());
            }
            bray_ir::MirFrameReference::Erased => self.wire.write_u32(1),
        }
    }
}
