use bray_bound_tree::CheckedMemoryOperationKind;
use bray_compiler_known::{CompilerKnownDeclarationKey, ImplementationHook, RepresentationRole};
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirBlockKind, MirEdge, MirImmediateValue, MirMemoryOperation, MirOperand,
    MirOperationKind, MirPlace, MirProjectionKind, MirStoreKind, MirTerminatorKind,
};
use bray_symbols::{NamedTypeSymbolId, StructFieldSymbolId, TypeData, TypeId};

use crate::lowering::LoweringError;

/// Lowers the built-in operations of ranges, generators, arrays and slices that make a cursor, advance one or count what
/// is left in one.
pub(crate) struct IterationLowerer<'a> {
    pub(crate) values: &'a bray_symbols::SemanticValueStore,
    pub(crate) symbols: &'a bray_symbols::AvailableCompilerKnownSymbols,
    pub(crate) builder: &'a mut bray_ir::MirUnitBuilder,
    pub(crate) source: bray_ir::MirSourceAnchor,
}

/// Where control goes after a step of a loop.
pub(crate) struct IterationStep {
    /// Reached with the next item.
    pub(crate) item: MirBlockId,
    /// The item, which only its own block sets.
    pub(crate) value: MirOperand,
    /// Reached when no items are left.
    pub(crate) exhausted: MirBlockId,
}

impl IterationLowerer<'_> {
    /// Lowers a built-in operation that makes a cursor from `input`, or that advances or counts the cursor that `input`
    /// borrows. Returns where the operation ends and its result.
    pub(super) fn cursor_operation(
        &mut self,
        block: MirBlockId,
        input: MirPlace,
        hook: ImplementationHook,
        result: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let values = self.values;

        let cursor = || {
            let TypeData::Borrow { target, .. } = *values.type_data(input.ty()) else {
                panic!("the step and the count of a cursor borrow the cursor");
            };

            input.project(MirProjectionKind::Dereference, target)
        };

        match hook {
            ImplementationHook::RangeSharedIterate => {
                Ok((block, MirOperand::Copy(input.project(MirProjectionKind::Dereference, result))))
            }
            ImplementationHook::RangeMoveIterate => Ok((block, MirOperand::Move(input))),
            ImplementationHook::RangeNext => self.range_next(block, &cursor(), result),
            ImplementationHook::RangeRemaining => self.range_remaining(block, &cursor(), result),
            ImplementationHook::UnknownRemaining => {
                Ok((block, Self::immediate_operand(result, MirImmediateValue::NullableAbsent)))
            }
            ImplementationHook::GeneratorSharedIterate | ImplementationHook::GeneratorMoveIterate => {
                let generator = values.unborrowed_type(input.ty());

                let value = if hook == ImplementationHook::GeneratorMoveIterate {
                    MirOperand::Move(input)
                } else {
                    MirOperand::Copy(input)
                };

                self.generator_cursor(block, value, generator, result, hook)
            }
            ImplementationHook::GeneratorSharedNext | ImplementationHook::GeneratorMoveNext => {
                self.generator_next(block, cursor(), result, hook)
            }
            ImplementationHook::SequenceIterate => Ok((block, self.sequence_cursor(block, input, result)?)),
            ImplementationHook::SequenceNext => self.sequence_next(block, &cursor(), result),
            ImplementationHook::SequenceRemaining => Ok((block, self.sequence_remaining(block, &cursor(), result)?)),
            ImplementationHook::ArrayMoveIterate => self.array_cursor(block, &input, result),
            ImplementationHook::ArrayMoveNext => self.array_next(block, &cursor(), result),
            ImplementationHook::ArrayMoveRemaining => Ok((block, self.array_remaining(block, &cursor(), result)?)),
            _ => panic!("only the operations of built-in cursors have an iteration body, not {hook:?}"),
        }
    }

    pub(super) fn cursor_field(&self, name: &str) -> StructFieldSymbolId {
        let key = CompilerKnownDeclarationKey::try_new(name).expect("a cursor field uses a catalog key");

        self.symbols
            .declaration_symbol(&key)
            .expect("a built-in cursor has its catalog fields")
    }

    pub(super) fn push_typed_value_operation(
        &mut self,
        block: MirBlockId,
        source: bray_ir::MirSourceAnchor,
        operation: MirOperationKind,
        ty: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let commit = self.builder.push_operation(block, source, operation, Some(ty))?;

        Ok(MirOperand::Value(commit.result().expect("a typed operation produces a value")))
    }

    pub(super) fn materialize_synthetic_place(
        &mut self,
        block: MirBlockId,
        source: bray_ir::MirSourceAnchor,
        value: MirOperand,
        ty: TypeId,
    ) -> Result<MirPlace, LoweringError> {
        let storage = self
            .builder
            .push_storage(source.clone(), bray_ir::MirStorageKind::Temporary, ty)?;

        let place = MirPlace::new(storage, [], ty);

        self.builder.push_operation(
            block,
            source,
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: place.clone(),
                value,
            },
            None,
        )?;

        Ok(place)
    }

    /// Returns the place that an operand reads, or a new one that holds its value.
    pub(crate) fn operand_place(&mut self, block: MirBlockId, value: &MirOperand) -> Result<MirPlace, LoweringError> {
        match value {
            MirOperand::Copy(place) | MirOperand::Move(place) => Ok(place.clone()),
            value => {
                let ty = self.builder.operand_type(value);

                self.materialize_synthetic_place(block, self.source.clone(), value.clone(), ty)
            }
        }
    }

    pub(super) fn push_nullable_present(
        &mut self,
        block: MirBlockId,
        source: bray_ir::MirSourceAnchor,
        value: MirOperand,
        ty: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        self.push_typed_value_operation(
            block,
            source,
            MirOperationKind::Aggregate(bray_ir::MirAggregate::new(
                bray_ir::MirAggregateKind::NullablePresent,
                [value],
            )),
            ty,
        )
    }

    pub(super) fn memory_value(
        &mut self,
        block: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        memory: MirMemoryOperation,
    ) -> Result<MirOperand, LoweringError> {
        let ty = memory
            .result_type()
            .expect("a memory observation of an iteration produces a value");

        self.push_typed_value_operation(block, source.clone(), MirOperationKind::Memory(Box::new(memory)), ty)
    }

    /// Counts the elements of an array or a slice through `sequence`, a borrow of it.
    pub(super) fn sequence_length(
        &mut self,
        block: MirBlockId,
        sequence: &MirPlace,
        integer: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        self.memory_value(
            block,
            &self.source.clone(),
            MirMemoryOperation::new(
                CheckedMemoryOperationKind::SequenceLength,
                [MirOperand::Copy(sequence.clone())],
                [sequence.ty()],
                Some(integer),
            ),
        )
    }

    /// Ends a block with a step of a loop. Where `available` holds, `take` gives the item. No items are left otherwise.
    pub(super) fn step(
        &mut self,
        block: MirBlockId,
        available: MirOperand,
        take: impl FnOnce(&mut Self, MirBlockId) -> Result<MirOperand, LoweringError>,
    ) -> Result<IterationStep, LoweringError> {
        let source = self.source.clone();

        let item = self.builder.push_block(source.clone(), MirBlockKind::Ordinary)?;
        let exhausted = self.builder.push_block(source.clone(), MirBlockKind::Ordinary)?;

        self.builder.set_terminator(
            block,
            source,
            MirTerminatorKind::Branch {
                condition: available,
                then_edge: MirEdge::new(item, []),
                else_edge: MirEdge::new(exhausted, []),
            },
        );

        let value = take(self, item)?;

        Ok(IterationStep { item, value, exhausted })
    }

    /// Ends a step of a cursor. Where `available` holds, `take` gives the present element. The cursor is exhausted
    /// otherwise.
    pub(super) fn next_element(
        &mut self,
        block: MirBlockId,
        available: MirOperand,
        result: TypeId,
        take: impl FnOnce(&mut Self, MirBlockId) -> Result<MirOperand, LoweringError>,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let source = self.source.clone();

        let item = self.builder.push_block(source.clone(), MirBlockKind::Ordinary)?;
        let join = self.builder.push_block(source.clone(), MirBlockKind::Ordinary)?;
        let output = self.builder.push_block_parameter(join, source.clone(), result)?;

        let absent = Self::immediate_operand(result, MirImmediateValue::NullableAbsent);

        self.builder.set_terminator(
            block,
            source.clone(),
            MirTerminatorKind::Branch {
                condition: available,
                then_edge: MirEdge::new(item, []),
                else_edge: MirEdge::new(join, [absent]),
            },
        );

        let present = take(self, item)?;

        self.builder
            .set_terminator(item, source, MirTerminatorKind::Goto(MirEdge::new(join, [present])));

        Ok((join, MirOperand::Value(output)))
    }

    /// Ends a step of a cursor that counts the elements it has given in `index`. `take` gives the present element at the
    /// index that it gets, where `sequence`, a borrow of an array or a slice, still has one.
    pub(super) fn next_indexed(
        &mut self,
        block: MirBlockId,
        index: &MirPlace,
        sequence: &MirPlace,
        result: TypeId,
        take: impl FnOnce(&mut Self, MirBlockId, MirOperand) -> Result<MirOperand, LoweringError>,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let available = self.has_element(block, index, sequence)?;

        self.next_element(block, available, result, |lowering, item| {
            let present = take(lowering, item, MirOperand::Copy(index.clone()))?;

            lowering.advance(item, index)?;

            Ok(present)
        })
    }

    /// Returns whether `sequence`, a borrow of an array or a slice, has an element at `index`.
    pub(super) fn has_element(
        &mut self,
        block: MirBlockId,
        index: &MirPlace,
        sequence: &MirPlace,
    ) -> Result<MirOperand, LoweringError> {
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;
        let length = self.sequence_length(block, sequence, index.ty())?;

        self.push_typed_value_operation(
            block,
            self.source.clone(),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::LessThan,
                left: MirOperand::Copy(index.clone()),
                right: length,
            },
            boolean,
        )
    }

    /// Adds one to the position of a cursor.
    pub(super) fn advance(&mut self, block: MirBlockId, index: &MirPlace) -> Result<(), LoweringError> {
        let source = self.source.clone();

        let next = self.push_typed_value_operation(
            block,
            source.clone(),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Add,
                left: MirOperand::Copy(index.clone()),
                right: crate::operand::integer_constant(self.values, index.ty(), 1)?,
            },
            index.ty(),
        )?;

        self.builder.push_operation(
            block,
            source,
            MirOperationKind::Store {
                kind: MirStoreKind::Assign,
                destination: index.clone(),
                value: next,
            },
            None,
        )?;

        Ok(())
    }

    pub(super) fn representation_type(&self, role: RepresentationRole) -> Result<TypeId, LoweringError> {
        let symbol = self
            .symbols
            .representation_symbol::<bray_symbols::StructSymbolId>(role)
            .expect("iteration requires its scalar representation");

        Ok(self.values.intern_non_generic_named_type(NamedTypeSymbolId::Struct(symbol))?)
    }

    pub(super) fn retained_source(source: &bray_ir::MirSourceAnchor) -> bray_ir::MirSourceAnchor {
        source.clone()
    }
    pub(super) fn retained_place(place: &MirPlace) -> MirPlace {
        place.clone()
    }
    pub(super) fn retained_operand(operand: &MirOperand) -> MirOperand {
        operand.clone()
    }
    pub(super) fn immediate_operand(ty: TypeId, value: MirImmediateValue) -> MirOperand {
        MirOperand::Immediate { value, ty }
    }
}

/// Lowers the body of a built-in operation that makes a cursor, advances one or counts what is left in one.
#[expect(
    clippy::too_many_arguments,
    reason = "callable synthesis retains its selected operation, closed semantic signature, stores, identity, and target"
)]
pub fn lower_iteration_callable(
    values: &bray_symbols::SemanticValueStore,
    symbols: &bray_symbols::AvailableCompilerKnownSymbols,
    unit: bray_ir::MirUnitId,
    callable: bray_symbols::CallableInstanceData,
    hook: ImplementationHook,
    parameters: &[TypeId],
    result: TypeId,
    target: &bray_ir::MirTargetContract,
) -> Result<bray_ir::MirUnit, crate::SyntheticLoweringError> {
    let lower = || -> Result<bray_ir::MirUnit, LoweringError> {
        let [parameter] = parameters else {
            panic!("an iteration operation has its receiver as its only input");
        };

        let source = bray_ir::MirSourceAnchor::CompilerProvidedCallable(callable.definition());

        let mut builder = bray_ir::MirUnitBuilder::for_compiler_provided_callable(
            bray_mir_construction::MirConstructionCapability::obtain(),
            unit,
            callable.definition(),
            target.clone(),
        );

        let entry = builder.push_block(source.clone(), MirBlockKind::Ordinary)?;

        let storage = builder.push_storage(source.clone(), bray_ir::MirStorageKind::Parameter(0), *parameter)?;

        let input = MirPlace::new(storage, [], *parameter);

        let mut lowering = IterationLowerer {
            values,
            symbols,
            builder: &mut builder,
            source: source.clone(),
        };

        let (completed, value) = lowering.cursor_operation(entry, input, hook, result)?;

        builder.set_terminator(completed, source, MirTerminatorKind::Return { value: Some(value) });

        Ok(builder.finish(entry))
    };

    lower().map_err(|cause| match cause {
        LoweringError::SemanticValue(cause) => crate::SyntheticLoweringError::SemanticValue(cause),
        LoweringError::MirCapacity(cause) => crate::SyntheticLoweringError::Capacity(cause),
    })
}
