use bray_compiler_known::{CompilerKnownDeclarationKey, ImplementationHook, RepresentationRole};
use bray_symbols::{
    BorrowKind, ConstantPlaceStep, ConstantValueData, ConstantValueId, ConstantValueKind, IntegerConstant,
    SemanticValueStore, SemanticValueStoreError, StructFieldSymbolId, TypeData, TypeId,
};

use super::memory::{self, ConstantMemory};
use crate::CheckerRequestContext;
use crate::representation::representation_type_for_context;

/// The fields of the cursor over the elements of a shared array or slice.
const SHARED_CURSOR: [&str; 2] = ["SequenceSharedCursorValues", "SequenceSharedCursorIndex"];

/// The fields of the cursor over the elements of an array or slice that it can change.
const MUTABLE_CURSOR: [&str; 2] = ["SequenceMutableCursorValues", "SequenceMutableCursorIndex"];

/// The fields of the cursor over the elements of an array that it owns.
const MOVE_CURSOR: [&str; 2] = ["ArrayMoveCursorValues", "ArrayMoveCursorIndex"];

/// Returns how many elements an operation copies into a new cursor.
pub(super) fn copied_elements(
    values: &SemanticValueStore,
    hook: ImplementationHook,
    arguments: &[ConstantValueId],
) -> usize {
    match (hook, arguments) {
        (ImplementationHook::ArrayMoveIterate, [array]) => elements(values, *array).map_or(0, <[_]>::len),
        _ => 0,
    }
}

/// Makes a cursor over a constant array or slice, or nothing when its elements aren't known yet.
pub(super) fn cursor<C: CheckerRequestContext + ?Sized>(
    context: &C,
    hook: ImplementationHook,
    source: ConstantValueId,
    cursor: TypeId,
) -> Result<Option<ConstantValueId>, SemanticValueStoreError> {
    let values = context.semantic_values();
    let source_data = values.constant_value_data(source);

    if let ConstantValueKind::Place { .. } = source_data.kind() {
        let element = element_type(values, source_data.ty());
        let slice = values.intern_type(TypeData::Slice(element))?;
        let borrow = memory::mutable_borrow_of(values, slice);

        let held = if source_data.ty() == borrow {
            source
        } else {
            let count = memory::place_length(values, source);

            memory::part_place(values, source, ConstantPlaceStep::Elements { start: 0, count }, borrow)
                .expect("an array has all its elements")
        };

        return cursor_value(context, MUTABLE_CURSOR, held, 0, cursor).map(Some);
    }

    let Some(elements) = elements(values, source) else {
        return Ok(None);
    };

    let source_type = source_data.ty();
    let element = element_type(values, source_type);

    let (fields, held) = match hook {
        ImplementationHook::SequenceIterate => {
            let slice = values.intern_type(TypeData::Slice(element))?;
            let borrow = values.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: slice })?;

            // The elements are interned constants, so the slice shares them with its source.
            let slice = values.intern_constant_value(ConstantValueData::new(
                slice,
                ConstantValueKind::array(elements.iter().copied()),
            ))?;

            (
                SHARED_CURSOR,
                values.intern_constant_value(ConstantValueData::new(borrow, ConstantValueKind::Borrowed(slice)))?,
            )
        }
        _ => {
            let TypeData::Array { length, .. } = *values.type_data(source_type) else {
                panic!("only an array moves its elements into a cursor, not {source_type:?}");
            };

            let nullable = values.intern_type(TypeData::Nullable(element))?;
            let array = values.intern_type(TypeData::Array { element: nullable, length })?;

            let present = elements
                .iter()
                .map(|element| {
                    values.intern_constant_value(ConstantValueData::new(
                        nullable,
                        ConstantValueKind::NullablePresent(*element),
                    ))
                })
                .collect::<Result<Vec<_>, _>>()?;

            (
                MOVE_CURSOR,
                values.intern_constant_value(ConstantValueData::new(array, ConstantValueKind::array(present)))?,
            )
        }
    };

    cursor_value(context, fields, held, 0, cursor).map(Some)
}

fn element_type(values: &SemanticValueStore, sequence: TypeId) -> TypeId {
    match *values.type_data(values.unborrowed_type(sequence)) {
        TypeData::Array { element, .. } | TypeData::Slice(element) => element,
        ref ty => panic!("only arrays and slices have the elements of a sequence, not {ty:?}"),
    }
}

/// Returns the next element of the cursor at a place in `memory`, and the memory after that step.
pub(super) fn next<C: CheckerRequestContext + ?Sized>(
    context: &C,
    hook: ImplementationHook,
    place: ConstantValueId,
    memory: Option<ConstantValueId>,
    result: TypeId,
) -> Result<Option<(ConstantValueId, ConstantValueId)>, SemanticValueStoreError> {
    let values = context.semantic_values();

    let (Some(memory), TypeData::Borrow { target, .. }) =
        (memory, values.type_data(values.constant_value_data(place).ty()))
    else {
        return Ok(None);
    };

    let memory = ConstantMemory::new(values, memory);
    let cursor = memory.load(place, *target);
    let data = values.constant_value_data(cursor);

    let ConstantValueKind::Product(parts) = data.kind() else {
        return Ok(None);
    };

    let find = |name| {
        let field = cursor_field(context, name);

        parts.iter().find(|(candidate, _)| *candidate == field)
    };

    let part = |name| find(name).expect("a constant cursor has all its fields").1;

    let fields = match hook {
        ImplementationHook::SequenceNext if find(MUTABLE_CURSOR[0]).is_some() => MUTABLE_CURSOR,
        ImplementationHook::SequenceNext => SHARED_CURSOR,
        _ => MOVE_CURSOR,
    };

    let [held, index] = fields.map(part);

    let index = match values.constant_value_data(index).kind() {
        ConstantValueKind::Integer(index) => index.to_u64(),
        _ => None,
    };

    let index = index.expect("the position of a cursor fits its type");

    let element = if let ConstantValueKind::Place { .. } = values.constant_value_data(held).kind() {
        let borrow = memory::mutable_borrow_of(values, element_type(values, values.constant_value_data(held).ty()));

        memory::part_place(values, held, ConstantPlaceStep::Element(index), borrow)
    } else {
        usize::try_from(index)
            .ok()
            .and_then(|index| elements(values, held)?.get(index).copied())
    };

    let Some(element) = element else {
        let absent = values.intern_constant_value(ConstantValueData::new(result, ConstantValueKind::NullableAbsent))?;

        return Ok(Some((absent, memory.id())));
    };

    // An element that a constant cursor already gave has nothing left to end, so it stays where it is.
    let advanced = cursor_value(context, fields, held, index + 1, data.ty())?;
    let memory = memory.store(place, advanced).0.id();

    if hook == ImplementationHook::ArrayMoveNext {
        return Ok(Some((element, memory)));
    }

    let TypeData::Nullable(borrow) = *values.type_data(result) else {
        panic!("a cursor gives a nullable element, not {result:?}");
    };

    let element = if fields == MUTABLE_CURSOR {
        element
    } else {
        values.intern_constant_value(ConstantValueData::new(borrow, ConstantValueKind::Borrowed(element)))?
    };

    let present = ConstantValueData::new(result, ConstantValueKind::NullablePresent(element));

    Ok(Some((values.intern_constant_value(present)?, memory)))
}

/// Returns how many elements a cursor still gives.
pub(super) fn remaining<C: CheckerRequestContext + ?Sized>(
    context: &C,
    cursor: ConstantValueId,
    result: TypeId,
) -> Result<Option<ConstantValueId>, SemanticValueStoreError> {
    let values = context.semantic_values();
    let data = values.constant_value_data(values.observed_constant_value(cursor));

    let ConstantValueKind::Product(parts) = data.kind() else {
        return Ok(None);
    };

    let part = |name| {
        let field = cursor_field(context, name);

        parts.iter().find(|(candidate, _)| *candidate == field).map(|(_, part)| *part)
    };

    let [held, index] = [SHARED_CURSOR, MUTABLE_CURSOR, MOVE_CURSOR]
        .into_iter()
        .find_map(|[held, index]| Some([part(held)?, part(index)?]))
        .expect("a constant cursor has all its fields");

    let ConstantValueKind::Integer(index) = values.constant_value_data(index).kind() else {
        panic!("the position of a cursor is an integer");
    };

    let length = if let ConstantValueKind::Place { .. } = values.constant_value_data(held).kind() {
        memory::place_length(values, held)
    } else if let Some(elements) = elements(values, held) {
        u64::try_from(elements.len()).expect("bounded constant sequence length fits u64")
    } else {
        return Ok(None);
    };

    let index = index.to_u64().expect("the position of a cursor fits its type");

    let left = ConstantValueKind::Integer(IntegerConstant::from_u64(length - index));

    values.intern_constant_value(ConstantValueData::new(result, left)).map(Some)
}

fn cursor_value<C: CheckerRequestContext + ?Sized>(
    context: &C,
    [values_field, index_field]: [&str; 2],
    held: ConstantValueId,
    index: u64,
    cursor: TypeId,
) -> Result<ConstantValueId, SemanticValueStoreError> {
    let values = context.semantic_values();

    let index = values.intern_constant_value(ConstantValueData::new(
        representation_type_for_context(context, RepresentationRole::ScalarUsize),
        ConstantValueKind::Integer(IntegerConstant::from_u64(index)),
    ))?;

    values.intern_constant_value(ConstantValueData::new(
        cursor,
        ConstantValueKind::product([
            (cursor_field(context, values_field), held),
            (cursor_field(context, index_field), index),
        ]),
    ))
}

fn cursor_field<C: CheckerRequestContext + ?Sized>(context: &C, name: &str) -> StructFieldSymbolId {
    let key = CompilerKnownDeclarationKey::try_new(name).expect("a cursor field uses a catalog key");

    context
        .available_compiler_known_symbols()
        .provider()
        .declaration_symbol(&key)
        .expect("a built-in cursor has its catalog fields")
}

fn elements(values: &SemanticValueStore, sequence: ConstantValueId) -> Option<&[ConstantValueId]> {
    match values.constant_value_data(values.observed_constant_value(sequence)).kind() {
        ConstantValueKind::Array(elements) => Some(elements),
        _ => None,
    }
}
