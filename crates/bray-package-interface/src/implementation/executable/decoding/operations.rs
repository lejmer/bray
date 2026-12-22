use bray_bound_tree::{
    ConstructionInputId, ConstructionTarget, ConversionTarget, PatternOperation, PatternProjection, SelectedConversion,
};
use bray_ir::{
    MirAggregate, MirAggregateKind, MirAnonymousCallableReference, MirBinaryOperator, MirCallableReference,
    MirConstruction, MirConstructionInput, MirExecutableTemplateId, MirImportedExecutableKey, MirNumericConversionKind,
    MirOperationKind, MirPanicCause, MirStoreKind, MirTextOperation, MirTextOperationKind, MirUnaryOperator,
};
use bray_symbols::{SemanticDecoder, SymbolOrdinal};

use crate::{ExecutableTemplateField, InterfaceMalformedCause, InterfaceSymbolResolver};

use super::super::support::{malformed, read_bool, read_u32, unknown_tag};
use super::memory::validate_decoded_nullable_query_types;
use super::unit::{Decoder, ExecutableTemplateDecodeError};

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn operation(&mut self) -> Result<MirOperationKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::Operation;

        match read_u32(&mut self.reader, field)? {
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
            34 => Ok(MirOperationKind::ReportPanic {
                report: self.place()?,
                runtime: self.runtime_reference()?,
            }),
            1 => Ok(MirOperationKind::Store {
                kind: self.store_kind()?,
                destination: self.place()?,
                value: self.operand()?,
            }),
            29 => {
                let operand = self.operand()?;

                let owner = if read_bool(&mut self.reader, ExecutableTemplateField::TraitViewOwner)? {
                    Some(std::sync::Arc::new(bray_ir::MirHiddenOwner {
                        ty: self.ty()?,
                        borrows: [self.callable_selection()?, self.callable_selection()?],
                    }))
                } else {
                    None
                };

                let count = self.count(ExecutableTemplateField::TraitViewEntryCount)?;
                let mut entries = self.items(count)?;

                for _ in 0..count {
                    entries.push(
                        if read_bool(&mut self.reader, ExecutableTemplateField::TraitViewEntryPresence)? {
                            let kind = read_u32(&mut self.reader, ExecutableTemplateField::TraitViewEntry)?;
                            let callable = self.callable_selection()?;

                            Some(match kind {
                                0 => bray_ir::MirTraitViewEntry::Callable(callable),
                                1 => bray_ir::MirTraitViewEntry::DefaultValue {
                                    callable,
                                    provider: self.exact_symbol()?,
                                },
                                other => return Err(unknown_tag(ExecutableTemplateField::TraitViewEntry, other)),
                            })
                        } else {
                            None
                        },
                    );
                }

                Ok(MirOperationKind::TraitView { operand, owner, entries: entries.into() })
            }
            30 => Ok(MirOperationKind::TraitViewMethod {
                operand: self.operand()?,
                slot: bray_symbols::SymbolOrdinal::new(read_u32(
                    &mut self.reader,
                    ExecutableTemplateField::TraitViewSlot,
                )?),
            }),
            2 => Ok(MirOperationKind::Borrow { kind: self.borrow_kind()?, place: self.place()? }),
            10 => Ok(MirOperationKind::SliceLength(self.place()?)),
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
                let count = self.count(ExecutableTemplateField::ConstructionInputCount)?;
                let mut inputs = self.items(count)?;

                for _ in 0..count {
                    inputs.push(self.construction_input()?);
                }

                Ok(MirOperationKind::Construct(MirConstruction::new(target, inputs)))
            }
            7 => Ok(MirOperationKind::Convert {
                operand: self.operand()?,
                conversion: self.conversion()?,
            }),
            8 => Ok(MirOperationKind::NumericConversion {
                kind: self.numeric_conversion_kind()?,
                operand: self.operand()?,
                contract: None,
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
                contract: None,
            }),
            33 => Ok(MirOperationKind::ReleaseOwnedStorage {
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
            19 => Ok(MirOperationKind::DeclaredCallable(MirCallableReference::new(
                self.callable_instance()?,
                self.value()?,
            ))),
            20 => {
                let identity = MirExecutableTemplateId::new(read_u32(
                    &mut self.reader,
                    ExecutableTemplateField::AnonymousCallable,
                )?);

                // A nested callable's template follows its owner's template within the family.
                if identity.raw() <= self.identity.raw() {
                    return Err(malformed(InterfaceMalformedCause::OrderingViolation {
                        field: ExecutableTemplateField::AnonymousCallable.into(),
                        previous: u64::from(self.identity.raw()),
                        actual: u64::from(identity.raw()),
                    }));
                }

                if identity.raw() >= self.family_size {
                    return Err(malformed(InterfaceMalformedCause::InvalidReference {
                        field: ExecutableTemplateField::AnonymousCallable.into(),
                        index: u64::from(identity.raw()),
                        available: u64::from(self.family_size),
                    }));
                }

                Ok(MirOperationKind::AnonymousCallable(MirAnonymousCallableReference::imported(
                    MirImportedExecutableKey::new(self.owner, identity),
                )))
            }
            21 => {
                let field = ExecutableTemplateField::NullableQueryKind;

                let kind = match read_u32(&mut self.reader, field)? {
                    0 => bray_ir::MirNullableQueryKind::IsPresent,
                    1 => bray_ir::MirNullableQueryKind::IsAbsent,
                    other => return Err(unknown_tag(field, other)),
                };

                let operand = self.operand()?;
                let operand_type = self.ty()?;
                let nullable_type = self.ty()?;
                let result_type = self.ty()?;

                validate_decoded_nullable_query_types(operand_type, nullable_type, result_type, self.semantics)?;

                Ok(MirOperationKind::NullableQuery(bray_ir::MirNullableQuery::new(
                    kind,
                    operand,
                    operand_type,
                    nullable_type,
                    result_type,
                )))
            }
            other => Err(unknown_tag(field, other)),
        }
    }

    fn cleanup_collection(&mut self) -> Result<Option<bray_ir::MirCleanupCollection>, ExecutableTemplateDecodeError> {
        if read_bool(&mut self.reader, ExecutableTemplateField::CleanupCollection)? {
            let collection = bray_ir::MirCleanupCollection::new(self.place()?, self.place()?);

            let retention = if read_bool(&mut self.reader, ExecutableTemplateField::CleanupRetention)? {
                Some(std::sync::Arc::new(self.frame_retention()?))
            } else {
                None
            };

            Ok(Some(collection.with_retention(retention)))
        } else {
            Ok(None)
        }
    }

    fn store_kind(&mut self) -> Result<MirStoreKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::StoreKind;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirStoreKind::Initialize),
            1 => Ok(MirStoreKind::Assign),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn borrow_kind(&mut self) -> Result<bray_symbols::BorrowKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::BorrowKind;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(bray_symbols::BorrowKind::Shared),
            1 => Ok(bray_symbols::BorrowKind::Mutable),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn unary_operator(&mut self) -> Result<MirUnaryOperator, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::UnaryOperator;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirUnaryOperator::Negate),
            1 => Ok(MirUnaryOperator::Not),
            2 => Ok(MirUnaryOperator::BitwiseNot),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn binary_operator(&mut self) -> Result<MirBinaryOperator, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::BinaryOperator;

        match read_u32(&mut self.reader, field)? {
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
            other => Err(unknown_tag(field, other)),
        }
    }

    fn aggregate_kind(&mut self) -> Result<MirAggregateKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::AggregateKind;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirAggregateKind::Tuple),
            1 => Ok(MirAggregateKind::Array),
            2 => Ok(MirAggregateKind::RepeatedArray),
            3 => Ok(MirAggregateKind::NullablePresent),
            4 => Ok(MirAggregateKind::Range),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn numeric_conversion_kind(&mut self) -> Result<MirNumericConversionKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::NumericConversionKind;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirNumericConversionKind::Truncate),
            other => Err(unknown_tag(field, other)),
        }
    }

    pub(super) fn construction_target(&mut self) -> Result<ConstructionTarget, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::ConstructionTarget;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(ConstructionTarget::Struct(self.exact_symbol()?)),
            1 => Ok(ConstructionTarget::UnionVariant(self.exact_symbol()?)),
            2 => Ok(ConstructionTarget::TypeForm {
                callable: self.callable_instance()?,
                requirement: self.implementation_requirement()?,
                witness: self.implementation()?,
            }),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn construction_input(&mut self) -> Result<MirConstructionInput, ExecutableTemplateDecodeError> {
        Ok(MirConstructionInput::new(
            self.construction_input_id()?,
            read_u32(&mut self.reader, ExecutableTemplateField::ConstructionInputOrdinal)?,
            self.operand()?,
        ))
    }

    fn construction_input_id(&mut self) -> Result<ConstructionInputId, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::ConstructionInput;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(ConstructionInputId::StructField(self.exact_symbol()?)),
            1 => Ok(ConstructionInputId::UnionPayloadField(self.exact_symbol()?)),
            2 => Ok(ConstructionInputId::CallableParameter(self.exact_symbol()?)),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn conversion(&mut self) -> Result<SelectedConversion, ExecutableTemplateDecodeError> {
        let source_type = self.ty()?;
        let target_type = self.ty()?;

        let field = ExecutableTemplateField::ConversionTarget;

        let target = match read_u32(&mut self.reader, field)? {
            0 => ConversionTarget::Identity,
            1 => ConversionTarget::BuiltInScalar,
            2 => {
                let count = self.count(ExecutableTemplateField::ConversionCount)?;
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
            },
            5 => ConversionTarget::CVariadicPromotion,
            6 => ConversionTarget::NullablePresent,
            7 => ConversionTarget::CallableContract,
            other => return Err(unknown_tag(field, other)),
        };

        Ok(SelectedConversion::new(source_type, target_type, target))
    }

    fn pattern_projection(&mut self) -> Result<PatternProjection, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::PatternProjection;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(PatternProjection::ProductField(self.exact_symbol()?)),
            1 => Ok(PatternProjection::TupleElement(SymbolOrdinal::new(read_u32(
                &mut self.reader,
                ExecutableTemplateField::ProjectionIndex,
            )?))),
            2 => Ok(PatternProjection::ActiveUnionPayloadField {
                variant: self.exact_symbol()?,
                field: self.exact_symbol()?,
            }),
            3 => Ok(PatternProjection::ElementFromStart(SymbolOrdinal::new(read_u32(
                &mut self.reader,
                ExecutableTemplateField::ProjectionIndex,
            )?))),
            4 => Ok(PatternProjection::ElementFromEnd(SymbolOrdinal::new(read_u32(
                &mut self.reader,
                ExecutableTemplateField::ProjectionIndex,
            )?))),
            5 => Ok(PatternProjection::NullableValue),
            6 => Ok(PatternProjection::OwnedTarget),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn pattern_operation(&mut self) -> Result<PatternOperation, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::PatternOperation;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(PatternOperation::Observe),
            1 => Ok(PatternOperation::SharedBorrow),
            2 => Ok(PatternOperation::MutableBorrow),
            3 => Ok(PatternOperation::Consume),
            4 => Ok(PatternOperation::Copy),
            5 => Ok(PatternOperation::Recovered),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn text_operation(&mut self) -> Result<MirTextOperation, ExecutableTemplateDecodeError> {
        let kind = self.text_kind()?;
        let operands = self.operands()?;
        let type_count = self.count(ExecutableTemplateField::OperandTypeCount)?;
        let mut operand_types = self.items(type_count)?;

        for _ in 0..type_count {
            operand_types.push(self.ty()?);
        }

        let field = ExecutableTemplateField::TextResultType;

        let result_type = match read_u32(&mut self.reader, field)? {
            0 => None,
            1 => Some(self.ty()?),
            other => return Err(unknown_tag(field, other)),
        };

        Ok(MirTextOperation::new(kind, operands, operand_types, result_type))
    }

    fn text_kind(&mut self) -> Result<MirTextOperationKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::TextOperation;

        match read_u32(&mut self.reader, field)? {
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
            15 => Ok(MirTextOperationKind::Compare),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn panic_cause(&mut self) -> Result<MirPanicCause, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::PanicCause;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(MirPanicCause::Message(self.operand()?)),
            1 => Ok(MirPanicCause::Assertion(self.optional_operand()?)),
            2 => Ok(MirPanicCause::ExplicitTestFailure(self.operand()?)),
            3 => Ok(MirPanicCause::MemoryLayoutSizeOverflow),
            4 => Ok(MirPanicCause::MemoryLayoutUnsupportedAlignment),
            other => Err(unknown_tag(field, other)),
        }
    }
}
