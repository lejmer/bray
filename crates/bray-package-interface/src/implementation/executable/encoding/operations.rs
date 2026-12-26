use std::hash::Hash;

use bray_base::StableDigestHasher;

use bray_bound_tree::{
    ConstructionInputId, ConstructionTarget, ConversionTarget, PatternOperation, PatternProjection, SelectedConversion,
};
use bray_ir::{
    MirAggregateKind, MirBinaryOperator, MirConstructionInput, MirHostOperation, MirNumericConversionKind,
    MirOperationKind, MirPanicCause, MirStoreKind, MirTextOperation, MirTextOperationKind, MirUnaryOperator,
};

use super::super::support::{write_bool, write_count};
use super::unit::{Encoder, EncodingPurpose, ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError};

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    pub(super) fn operation(
        &mut self,
        operation: &MirOperationKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match operation {
            MirOperationKind::SuppressReport { report, incident, runtime } => {
                self.wire.write_u32(32);
                self.place(report)?;
                self.place(incident)?;
                self.runtime_reference(*runtime);
            }
            MirOperationKind::ReportPanic { report, runtime } => {
                self.wire.write_u32(34);
                self.place(report)?;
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
                self.callable_selection(callable)?;
            }
            MirOperationKind::Store { kind, destination, value } => {
                self.wire.write_u32(1);
                self.store_kind(*kind);
                self.place(destination)?;
                self.operand(value)?;
            }
            MirOperationKind::TraitView { operand, owner, entries } => {
                self.wire.write_u32(29);
                self.operand(operand)?;
                write_bool(&mut self.wire, owner.is_some());

                if let Some(owner) = owner {
                    self.ty(owner.ty)?;

                    for borrow in &owner.borrows {
                        self.callable_selection(borrow)?;
                    }
                }

                write_count(&mut self.wire, entries.len());

                for entry in entries.iter() {
                    write_bool(&mut self.wire, entry.is_some());

                    if let Some(entry) = entry {
                        self.wire.write_u32(match entry {
                            bray_ir::MirTraitViewEntry::Callable(_) => 0,
                            bray_ir::MirTraitViewEntry::DefaultValue { .. } => 1,
                            bray_ir::MirTraitViewEntry::Consuming(_) => 2,
                        });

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
            MirOperationKind::SliceLength(place) => {
                self.wire.write_u32(10);
                self.place(place)?;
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
            MirOperationKind::Binary { operator, left, right } => {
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
            MirOperationKind::Convert { operand, conversion } => {
                self.wire.write_u32(7);
                self.operand(operand)?;
                self.conversion(conversion)?;
            }
            MirOperationKind::NumericConversion { kind, operand, .. } => {
                self.wire.write_u32(8);
                self.numeric_conversion_kind(*kind);
                self.operand(operand)?;
            }
            MirOperationKind::PatternProjection { subject, projection, operation } => {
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
            MirOperationKind::ReleaseOwnedStorage { place, .. } => {
                self.wire.write_u32(33);
                self.place(place)?;
                self.cleanup_collection(operation.cleanup_collection())?;
            }
            MirOperationKind::Destroy { place, .. } => {
                self.wire.write_u32(16);
                self.place(place)?;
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
                self.wire
                    .write_u32(if matches!(operation, MirOperationKind::AdmitOutgoing { .. }) {
                        22
                    } else {
                        23
                    });

                self.outgoing_owner(owner)?;
                self.runtime_reference(*runtime);
            }
            MirOperationKind::Host(operation) if self.purpose == EncodingPurpose::CodegenContent => {
                self.wire.write_u32(24);
                self.host_operation(operation)?;
            }
            MirOperationKind::Host(_) => {
                return Err(ExecutableTemplateEncodeError::InvalidUnitKind);
            }
        }

        Ok(())
    }

    fn host_operation(&mut self, operation: &MirHostOperation) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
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
            MirHostOperation::ExecuteRoot { entry, root, execution, runtime } => {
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
            MirHostOperation::ResolveRootTerminal { entry, error, completion, panic, entry_failure } => {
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

    pub(super) fn unary_operator(&mut self, operator: MirUnaryOperator) {
        self.wire.write_u32(match operator {
            MirUnaryOperator::Negate => 0,
            MirUnaryOperator::Not => 1,
            MirUnaryOperator::BitwiseNot => 2,
            MirUnaryOperator::CountOnes => 3,
            MirUnaryOperator::CountLeadingZeros => 4,
            MirUnaryOperator::CountTrailingZeros => 5,
            MirUnaryOperator::ReverseBytes => 6,
        });
    }

    pub(super) fn binary_operator(&mut self, operator: MirBinaryOperator) {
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
            MirBinaryOperator::AddOverflows => 21,
            MirBinaryOperator::SubtractOverflows => 22,
            MirBinaryOperator::MultiplyOverflows => 23,
            MirBinaryOperator::RotateLeft => 24,
            MirBinaryOperator::RotateRight => 25,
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

    pub(super) fn construction_target(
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
            ConstructionTarget::TypeForm { callable, requirement, witness } => {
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

    fn conversion(&mut self, conversion: &SelectedConversion) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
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
            ConversionTarget::Trait { member, fulfillment, requirement, witness } => {
                self.wire.write_u32(3);
                self.callable_instance(*member)?;
                self.callable_instance(*fulfillment)?;
                self.implementation_requirement(*requirement)?;
                self.implementation(*witness)?;
            }
            ConversionTarget::TraitConstraint { member, requirement } => {
                self.wire.write_u32(4);
                self.callable_instance(*member)?;
                self.implementation_requirement(*requirement)?;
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

    fn text_operation(&mut self, operation: &MirTextOperation) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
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
            MirTextOperationKind::Compare => 15,
        });
    }

    fn panic_cause(&mut self, cause: &MirPanicCause) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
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
}
