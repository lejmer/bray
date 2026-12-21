use bray_bound_tree::{CheckedMemoryOperationKind, ConstructionInputId, ConstructionTarget};
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirBlockKind, MirConstruction, MirConstructionInput, MirEdge, MirFieldReference,
    MirMemoryOperation, MirOperand, MirOperationKind, MirPlace, MirProjectionKind, MirStoreKind, MirTerminatorKind,
};
use bray_symbols::{BorrowKind, NamedTypeSymbolId, TypeData, TypeId};

use crate::lowering::LoweringError;
use crate::synthetic::iteration::IterationLowerer;

impl IterationLowerer<'_> {
    pub(crate) fn generator_cursor(
        &mut self,
        mut block: MirBlockId,
        value: MirOperand,
        generator_type: TypeId,
        cursor_type: TypeId,
        hook: ImplementationHook,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let source = self.source.clone();

        let TypeData::Generator(element) = *self.values.type_data(generator_type) else {
            panic!("generator iteration requires its selected generator type");
        };

        let inputs = if hook == ImplementationHook::GeneratorSharedIterate {
            let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
            let zero = crate::operand::integer_constant(self.values, integer, 0)?;

            vec![
                MirConstructionInput::new(
                    ConstructionInputId::StructField(self.cursor_field("GeneratorSharedCursorValues")),
                    0,
                    value,
                ),
                MirConstructionInput::new(
                    ConstructionInputId::StructField(self.cursor_field("GeneratorSharedCursorIndex")),
                    1,
                    zero,
                ),
            ]
        } else {
            assert_eq!(hook, ImplementationHook::GeneratorMoveIterate);

            let owned =
                self.materialize_synthetic_place(block, Self::retained_source(&source), value, generator_type)?;

            block = self.reverse_generator(block, &owned, element)?;

            vec![MirConstructionInput::new(
                ConstructionInputId::StructField(self.cursor_field("GeneratorMoveCursorValues")),
                0,
                MirOperand::Move(owned),
            )]
        };

        let TypeData::Named {
            definition: NamedTypeSymbolId::Struct(definition), ..
        } = *self.values.type_data(cursor_type)
        else {
            panic!("selected generator cursor is a compiler-owned struct");
        };

        let result = self.push_typed_value_operation(
            block,
            source,
            MirOperationKind::Construct(MirConstruction::new(ConstructionTarget::Struct(definition), inputs)),
            cursor_type,
        )?;

        Ok((block, result))
    }

    pub(crate) fn generator_next(
        &mut self,
        block: MirBlockId,
        cursor: MirPlace,
        result: TypeId,
        hook: ImplementationHook,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let TypeData::Nullable(element) = *self.values.type_data(result) else {
            panic!("selected generator next returns a nullable element");
        };

        match hook {
            ImplementationHook::GeneratorMoveNext => self.generator_move_next(block, cursor, element, result),
            ImplementationHook::GeneratorSharedNext => self.generator_shared_next(block, cursor, element, result),
            hook => panic!("selected generator next has a generator hook, found {hook:?}"),
        }
    }

    /// Advances an owning generator cursor and moves its next element out.
    fn generator_move_next(
        &mut self,
        block: MirBlockId,
        cursor: MirPlace,
        element: TypeId,
        result: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let source = self.source.clone();

        let generator = self.values.intern_type(TypeData::Generator(element))?;

        let values = cursor.project(
            MirProjectionKind::Field(MirFieldReference::Struct(self.cursor_field("GeneratorMoveCursorValues"))),
            generator,
        );

        let borrowed = self.generator_buffer_borrow(block, &source, values)?;
        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        let count = self.memory_value(
            block,
            &source,
            MirMemoryOperation::new(
                CheckedMemoryOperationKind::RawBufferInitializedCount,
                [MirOperand::Copy(Self::retained_place(&borrowed))],
                [borrowed.ty()],
                Some(integer),
            ),
        )?;

        let zero = crate::operand::integer_constant(self.values, integer, 0)?;

        let available = self.push_typed_value_operation(
            block,
            Self::retained_source(&source),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::GreaterThan,
                left: count,
                right: zero,
            },
            boolean,
        )?;

        self.next_element(block, available, result, |lowering, item| {
            let value = lowering.memory_value(
                item,
                &source,
                MirMemoryOperation::new(
                    CheckedMemoryOperationKind::RawBufferPop { element },
                    [MirOperand::Copy(Self::retained_place(&borrowed))],
                    [borrowed.ty()],
                    Some(element),
                ),
            )?;

            lowering.push_nullable_present(item, Self::retained_source(&source), value, result)
        })
    }

    /// Advances a shared generator cursor and yields its next element.
    fn generator_shared_next(
        &mut self,
        block: MirBlockId,
        cursor: MirPlace,
        element: TypeId,
        result: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let source = self.source.clone();

        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;

        let slice = self.values.intern_type(TypeData::Slice(element))?;

        let borrowed = self
            .values
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: slice })?;

        let generator = self.values.intern_type(TypeData::Generator(element))?;

        let generator_borrow = self
            .values
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: generator })?;

        let owner = cursor.project(
            MirProjectionKind::Field(MirFieldReference::Struct(self.cursor_field("GeneratorSharedCursorValues"))),
            generator_borrow,
        );

        let values = self.memory_value(
            block,
            &source,
            MirMemoryOperation::new(
                CheckedMemoryOperationKind::RawBufferInitializedSlice,
                [MirOperand::Copy(owner)],
                [generator_borrow],
                Some(borrowed),
            ),
        )?;

        let values = self.materialize_synthetic_place(block, Self::retained_source(&source), values, borrowed)?;

        let index = cursor.project(
            MirProjectionKind::Field(MirFieldReference::Struct(self.cursor_field("GeneratorSharedCursorIndex"))),
            integer,
        );

        self.next_indexed(block, &index, &values, result, |lowering, item, index| {
            let element = values
                .project(MirProjectionKind::Dereference, slice)
                .project(MirProjectionKind::Index(index), element);

            lowering.push_nullable_present(item, Self::retained_source(&source), MirOperand::Copy(element), result)
        })
    }

    fn reverse_generator(
        &mut self,
        block: MirBlockId,
        owner: &MirPlace,
        element: TypeId,
    ) -> Result<MirBlockId, LoweringError> {
        let source = self.source.clone();
        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        let buffer = self.generator_buffer_borrow(block, &source, Self::retained_place(owner))?;

        let count = self.memory_value(
            block,
            &source,
            MirMemoryOperation::new(
                CheckedMemoryOperationKind::RawBufferInitializedCount,
                [MirOperand::Copy(Self::retained_place(&buffer))],
                [buffer.ty()],
                Some(integer),
            ),
        )?;

        let slice = self.values.intern_type(TypeData::Slice(element))?;

        let borrowed = self
            .values
            .intern_type(TypeData::Borrow { kind: BorrowKind::Mutable, target: slice })?;

        let values = self.memory_value(
            block,
            &source,
            MirMemoryOperation::new(
                CheckedMemoryOperationKind::RawBufferInitializedSliceMut,
                [MirOperand::Copy(buffer.clone())],
                [buffer.ty()],
                Some(borrowed),
            ),
        )?;

        let values = self.materialize_synthetic_place(block, Self::retained_source(&source), values, borrowed)?;

        let zero = crate::operand::integer_constant(self.values, integer, 0)?;
        let one = crate::operand::integer_constant(self.values, integer, 1)?;
        let two = crate::operand::integer_constant(self.values, integer, 2)?;

        let half = self.push_typed_value_operation(
            block,
            Self::retained_source(&source),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Divide,
                left: Self::retained_operand(&count),
                right: two,
            },
            integer,
        )?;

        let count = self.materialize_synthetic_place(block, Self::retained_source(&source), count, integer)?;

        let half = self.materialize_synthetic_place(block, Self::retained_source(&source), half, integer)?;

        let header = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let index = self
            .builder
            .push_block_parameter(header, Self::retained_source(&source), integer)?;

        let index = self.materialize_synthetic_place(
            header,
            Self::retained_source(&source),
            MirOperand::Value(index),
            integer,
        )?;

        let index = MirOperand::Copy(index);

        let body = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let done = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        self.builder.set_terminator(
            block,
            Self::retained_source(&source),
            MirTerminatorKind::Goto(MirEdge::new(header, [zero])),
        );

        let condition = self.push_typed_value_operation(
            header,
            Self::retained_source(&source),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::LessThan,
                left: Self::retained_operand(&index),
                right: MirOperand::Copy(half),
            },
            boolean,
        )?;

        self.builder.set_terminator(
            header,
            Self::retained_source(&source),
            MirTerminatorKind::Branch {
                condition,
                then_edge: MirEdge::new(body, []),
                else_edge: MirEdge::new(done, []),
            },
        );

        let right = self.push_typed_value_operation(
            body,
            Self::retained_source(&source),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Subtract,
                left: MirOperand::Copy(count),
                right: Self::retained_operand(&index),
            },
            integer,
        )?;

        let right = self.push_typed_value_operation(
            body,
            Self::retained_source(&source),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Subtract,
                left: right,
                right: Self::retained_operand(&one),
            },
            integer,
        )?;

        let slice_place = values.project(MirProjectionKind::Dereference, slice);

        let left = slice_place.project(MirProjectionKind::Index(Self::retained_operand(&index)), element);

        let right = slice_place.project(MirProjectionKind::Index(right), element);

        // Both slots stay within the admitted initialized prefix. No fallible work occurs during the swap.
        let temporary = self.materialize_synthetic_place(
            body,
            Self::retained_source(&source),
            MirOperand::Move(Self::retained_place(&left)),
            element,
        )?;

        self.builder.push_operation(
            body,
            Self::retained_source(&source),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: left,
                value: MirOperand::Move(Self::retained_place(&right)),
            },
            None,
        )?;

        self.builder.push_operation(
            body,
            Self::retained_source(&source),
            MirOperationKind::Store {
                kind: MirStoreKind::Initialize,
                destination: right,
                value: MirOperand::Move(temporary),
            },
            None,
        )?;

        let next = self.push_typed_value_operation(
            body,
            Self::retained_source(&source),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Add,
                left: index,
                right: one,
            },
            integer,
        )?;

        self.builder
            .set_terminator(body, source, MirTerminatorKind::Goto(MirEdge::new(header, [next])));

        Ok(done)
    }

    fn generator_buffer_borrow(
        &mut self,
        block: MirBlockId,
        source: &bray_ir::MirSourceAnchor,
        place: MirPlace,
    ) -> Result<MirPlace, LoweringError> {
        let kind = BorrowKind::Mutable;

        let ty = self.values.intern_type(TypeData::Borrow { kind, target: place.ty() })?;

        let value =
            self.push_typed_value_operation(block, source.clone(), MirOperationKind::Borrow { kind, place }, ty)?;

        self.materialize_synthetic_place(block, source.clone(), value, ty)
    }
}
