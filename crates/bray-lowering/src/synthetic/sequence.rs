use bray_bound_tree::{ConstructionInputId, ConstructionTarget};
use bray_compiler_known::{CompilerKnownDeclarationKey, RepresentationRole};
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirBlockKind, MirConstruction, MirConstructionInput, MirEdge, MirFieldReference,
    MirImmediateValue, MirOperand, MirOperationKind, MirPlace, MirProjectionKind, MirStorageKind, MirStoreKind,
    MirTerminatorKind,
};
use bray_symbols::{BorrowKind, ConstantTermId, GenericArgument, NamedTypeSymbolId, TypeData, TypeId};

use super::iteration::{IterationLowerer, IterationStep};
use crate::lowering::LoweringError;

/// Returns the names of the fields that hold the elements and the position of a cursor over borrowed elements.
const fn cursor_fields(kind: BorrowKind) -> [&'static str; 2] {
    match kind {
        BorrowKind::Shared => ["SequenceSharedCursorValues", "SequenceSharedCursorIndex"],
        BorrowKind::Mutable => ["SequenceMutableCursorValues", "SequenceMutableCursorIndex"],
    }
}

/// The parts of a cursor over borrowed elements.
struct BorrowedSequence {
    kind: BorrowKind,
    /// The borrow of the slice that has the elements.
    values: MirPlace,
    /// The position of the next element.
    index: MirPlace,
    slice: TypeId,
    element: TypeId,
}

impl BorrowedSequence {
    /// Returns the place of the element at an index.
    fn element(&self, index: MirOperand) -> MirPlace {
        self.values
            .project(MirProjectionKind::Dereference, self.slice)
            .project(MirProjectionKind::Index(index), self.element)
    }
}

impl IterationLowerer<'_> {
    /// Makes the cursor over the elements of a borrowed array or slice.
    pub(crate) fn sequence_cursor(
        &mut self,
        block: MirBlockId,
        input: MirPlace,
        cursor: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let TypeData::Borrow { kind, target } = *self.values.type_data(input.ty()) else {
            panic!("the elements of a sequence are borrowed through a borrow of it");
        };

        let values = match *self.values.type_data(target) {
            TypeData::Array { element, .. } => {
                let slice = self.values.intern_type(TypeData::Slice(element))?;

                let elements = input
                    .project(MirProjectionKind::Dereference, target)
                    .project(MirProjectionKind::Slice { start: None, end: None }, slice);

                self.borrowed(block, kind, elements)?
            }
            // A mutable borrow moves into the cursor.
            TypeData::Slice(_) if kind == BorrowKind::Mutable => MirOperand::Move(input),
            TypeData::Slice(_) => MirOperand::Copy(input),
            _ => panic!("only arrays and slices have the elements of a sequence, not {target:?}"),
        };

        let TypeData::Named {
            definition: NamedTypeSymbolId::Struct(definition), ..
        } = *self.values.type_data(cursor)
        else {
            panic!("the cursor over a sequence is a built-in struct");
        };

        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
        let start = crate::operand::integer_constant(self.values, integer, 0)?;

        let inputs = cursor_fields(kind)
            .into_iter()
            .zip([values, start])
            .zip(0..)
            .map(|((field, value), ordinal)| {
                MirConstructionInput::new(ConstructionInputId::StructField(self.cursor_field(field)), ordinal, value)
            })
            .collect::<Vec<_>>();

        self.push_typed_value_operation(
            block,
            self.source.clone(),
            MirOperationKind::Construct(MirConstruction::new(ConstructionTarget::Struct(definition), inputs)),
            cursor,
        )
    }

    /// Ends a block by borrowing the next element of a cursor over borrowed elements, as a `borrow`. The element goes to
    /// one block and the end of the sequence to another.
    pub(crate) fn sequence_step(
        &mut self,
        block: MirBlockId,
        cursor: &MirPlace,
        borrow: TypeId,
    ) -> Result<IterationStep, LoweringError> {
        let sequence = self.borrowed_sequence(cursor, borrow)?;
        let available = self.has_element(block, &sequence.index, &sequence.values)?;

        self.step(block, available, |lowering, item| {
            // The position moves on while the body still uses the element.
            let position = MirOperand::Copy(sequence.index.clone());

            let position =
                lowering.materialize_synthetic_place(item, lowering.source.clone(), position, sequence.index.ty())?;

            lowering.advance(item, &sequence.index)?;

            lowering.borrowed(item, sequence.kind, sequence.element(MirOperand::Copy(position)))
        })
    }

    /// Advances a cursor over borrowed elements and borrows the next one.
    pub(super) fn sequence_next(
        &mut self,
        block: MirBlockId,
        cursor: &MirPlace,
        result: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let TypeData::Nullable(borrow) = *self.values.type_data(result) else {
            panic!("the step of a cursor gives a nullable element");
        };

        let sequence = self.borrowed_sequence(cursor, borrow)?;

        self.next_indexed(block, &sequence.index, &sequence.values, result, |lowering, item, index| {
            let borrowed = lowering.borrowed(item, sequence.kind, sequence.element(index))?;

            lowering.push_nullable_present(item, lowering.source.clone(), borrowed, result)
        })
    }

    /// Returns the parts of a cursor that gives its elements as a `borrow`.
    fn borrowed_sequence(&self, cursor: &MirPlace, borrow: TypeId) -> Result<BorrowedSequence, LoweringError> {
        let TypeData::Borrow { kind, target: element } = *self.values.type_data(borrow) else {
            panic!("a cursor over borrowed elements gives borrows of them");
        };

        let slice = self.values.intern_type(TypeData::Slice(element))?;
        let elements = self.values.intern_type(TypeData::Borrow { kind, target: slice })?;
        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;

        let [values, index] = cursor_fields(kind);

        Ok(BorrowedSequence {
            kind,
            values: self.cursor_part(cursor, values, elements),
            index: self.cursor_part(cursor, index, integer),
            slice,
            element,
        })
    }

    /// Makes the cursor that owns the elements of an array. It holds each element as a nullable value, so that ending the
    /// cursor ends the elements that it didn't give.
    pub(super) fn array_cursor(
        &mut self,
        block: MirBlockId,
        input: &MirPlace,
        cursor: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let source = self.source.clone();

        let TypeData::Array { element, length } = *self.values.type_data(input.ty()) else {
            panic!("only an array moves its elements into a cursor");
        };

        let held = self.values.intern_type(TypeData::Nullable(element))?;
        let elements = self.values.intern_type(TypeData::Array { element: held, length })?;
        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        let storage = self.builder.push_storage(source.clone(), MirStorageKind::Temporary, cursor)?;

        let result = MirPlace::new(storage, [], cursor);
        let values = self.cursor_part(&result, "ArrayMoveCursorValues", elements);

        // Until the elements have moved, the position counts them. The cursor can't end before then.
        let index = self.cursor_part(&result, "ArrayMoveCursorIndex", integer);

        let zero = crate::operand::integer_constant(self.values, integer, 0)?;

        self.initialize(block, index.clone(), zero.clone())?;

        let borrowed = self.borrowed(block, BorrowKind::Shared, input.clone())?;

        let borrow = self
            .values
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: input.ty() })?;

        let borrowed = self.materialize_synthetic_place(block, source.clone(), borrowed, borrow)?;

        let count = self.sequence_length(block, &borrowed, integer)?;
        let count = self.materialize_synthetic_place(block, source.clone(), count, integer)?;

        let header = self.builder.push_block(source.clone(), MirBlockKind::Ordinary)?;
        let body = self.builder.push_block(source.clone(), MirBlockKind::Ordinary)?;
        let done = self.builder.push_block(source.clone(), MirBlockKind::Ordinary)?;

        self.builder
            .set_terminator(block, source.clone(), MirTerminatorKind::Goto(MirEdge::new(header, [])));

        let condition = self.push_typed_value_operation(
            header,
            source.clone(),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::LessThan,
                left: MirOperand::Copy(index.clone()),
                right: MirOperand::Copy(count),
            },
            boolean,
        )?;

        self.builder.set_terminator(
            header,
            source.clone(),
            MirTerminatorKind::Branch {
                condition,
                then_edge: MirEdge::new(body, []),
                else_edge: MirEdge::new(done, []),
            },
        );

        let at = |place: &MirPlace, ty| place.project(MirProjectionKind::Index(MirOperand::Copy(index.clone())), ty);

        let present = self.push_nullable_present(body, source.clone(), MirOperand::Move(at(input, element)), held)?;

        self.initialize(body, at(&values, held), present)?;
        self.advance(body, &index)?;

        self.builder
            .set_terminator(body, source, MirTerminatorKind::Goto(MirEdge::new(header, [])));

        self.initialize(done, index, zero)?;

        Ok((done, MirOperand::Move(result)))
    }

    /// Advances a cursor that owns the elements of an array and moves the next one out.
    pub(super) fn array_next(
        &mut self,
        block: MirBlockId,
        cursor: &MirPlace,
        result: TypeId,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let length = self.cursor_length(cursor);
        let elements = self.values.intern_type(TypeData::Array { element: result, length })?;
        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;

        let values = self.cursor_part(cursor, "ArrayMoveCursorValues", elements);
        let index = self.cursor_part(cursor, "ArrayMoveCursorIndex", integer);

        let borrowed = self.borrowed(block, BorrowKind::Shared, values.clone())?;

        let borrow = self
            .values
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: elements })?;

        let borrowed = self.materialize_synthetic_place(block, self.source.clone(), borrowed, borrow)?;

        self.next_indexed(block, &index, &borrowed, result, |lowering, item, index| {
            let held = values.project(MirProjectionKind::Index(index), result);

            let taken = lowering.materialize_synthetic_place(
                item,
                lowering.source.clone(),
                MirOperand::Move(held.clone()),
                result,
            )?;

            lowering.initialize(item, held, Self::immediate_operand(result, MirImmediateValue::NullableAbsent))?;

            Ok(MirOperand::Move(taken))
        })
    }

    /// Counts the elements that a cursor over borrowed elements still gives, as a present value of type `result`.
    pub(super) fn sequence_remaining(
        &mut self,
        block: MirBlockId,
        cursor: &MirPlace,
        result: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let TypeData::Named { definition, substitution } = *self.values.type_data(cursor.ty()) else {
            panic!("the cursor over a sequence is a built-in struct");
        };

        let mutable =
            CompilerKnownDeclarationKey::try_new("SequenceMutableCursor").expect("a cursor uses a catalog key");

        let kind = if self.symbols.declaration_symbol(&mutable).map(NamedTypeSymbolId::Struct) == Some(definition) {
            BorrowKind::Mutable
        } else {
            BorrowKind::Shared
        };

        let element = self
            .values
            .generic_substitution_data(substitution)
            .bindings()
            .iter()
            .find_map(|binding| match binding.argument() {
                GenericArgument::Type(element) => Some(element),
                GenericArgument::Constant(_) => None,
            })
            .expect("the cursor over a sequence has its element type as an argument");

        let slice = self.values.intern_type(TypeData::Slice(element))?;
        let elements = self.values.intern_type(TypeData::Borrow { kind, target: slice })?;
        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;

        let [values, index] = cursor_fields(kind);

        let values = self.cursor_part(cursor, values, elements);
        let index = self.cursor_part(cursor, index, integer);
        let length = self.sequence_length(block, &values, integer)?;

        self.elements_after(block, index, length, result)
    }

    /// Counts the elements that a cursor which owns the elements of an array still gives, as a present value of type
    /// `result`.
    pub(super) fn array_remaining(
        &mut self,
        block: MirBlockId,
        cursor: &MirPlace,
        result: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let integer = self.representation_type(RepresentationRole::ScalarUsize)?;
        let index = self.cursor_part(cursor, "ArrayMoveCursorIndex", integer);

        let length = MirOperand::ConstantTerm { term: self.cursor_length(cursor), ty: integer };

        self.elements_after(block, index, length, result)
    }

    /// Counts the elements from the position of a cursor on. The position never passes the length. The declarations say
    /// `usize`, so the function presents the number as the `usize?` of `FiniteIterator`.
    fn elements_after(
        &mut self,
        block: MirBlockId,
        index: MirPlace,
        length: MirOperand,
        result: TypeId,
    ) -> Result<MirOperand, LoweringError> {
        let integer = index.ty();

        let count = self.push_typed_value_operation(
            block,
            self.source.clone(),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Subtract,
                left: length,
                right: MirOperand::Copy(index),
            },
            integer,
        )?;

        self.push_nullable_present(block, self.source.clone(), count, result)
    }

    /// Returns the length of the array whose elements a cursor owns.
    fn cursor_length(&self, cursor: &MirPlace) -> ConstantTermId {
        let TypeData::Named { substitution, .. } = *self.values.type_data(cursor.ty()) else {
            panic!("the cursor over an array is a built-in struct");
        };

        self.values
            .generic_substitution_data(substitution)
            .bindings()
            .iter()
            .find_map(|binding| match binding.argument() {
                GenericArgument::Constant(length) => Some(length),
                GenericArgument::Type(_) => None,
            })
            .expect("the cursor over an array has its length as an argument")
    }

    fn cursor_part(&self, cursor: &MirPlace, field: &str, ty: TypeId) -> MirPlace {
        cursor.project(
            MirProjectionKind::Field(MirFieldReference::Struct(self.cursor_field(field))),
            ty,
        )
    }

    fn borrowed(&mut self, block: MirBlockId, kind: BorrowKind, place: MirPlace) -> Result<MirOperand, LoweringError> {
        let ty = self.values.intern_type(TypeData::Borrow { kind, target: place.ty() })?;

        self.push_typed_value_operation(block, self.source.clone(), MirOperationKind::Borrow { kind, place }, ty)
    }

    fn initialize(&mut self, block: MirBlockId, destination: MirPlace, value: MirOperand) -> Result<(), LoweringError> {
        self.builder.push_operation(
            block,
            self.source.clone(),
            MirOperationKind::Store { kind: MirStoreKind::Initialize, destination, value },
            None,
        )?;

        Ok(())
    }
}
