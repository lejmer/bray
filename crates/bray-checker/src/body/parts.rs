use std::sync::Arc;

use bray_bound_tree::{PatternProjection, StorageProjection};
use bray_ir::{MirFieldReference, MirProjectionKind};
use bray_symbols::{SemanticValueStore, SymbolOrdinal, TypeData, TypeId};

use super::paths::PathStep;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Splits a term into the value it starts from and the parts written since.
pub(super) fn overlay(term: &ExecutionCondition) -> (&ExecutionCondition, &[(StorageProjection, ExecutionCondition)]) {
    match term.kind() {
        ExecutionConditionKind::Constructed(base, parts) => (base, parts),
        _ => (term, &[]),
    }
}

/// Returns the value that a term starts from, before the body replaced parts of it or of the values that it lies in. A
/// part that the body replaced whole starts from what replaced it.
pub(super) fn original(term: &ExecutionCondition) -> ExecutionCondition {
    match term.kind() {
        ExecutionConditionKind::Constructed(base, _) => original(base),
        ExecutionConditionKind::Projection(part, value) => {
            match overlay(value).1.iter().find(|(written, _)| written == part) {
                Some((_, replaced)) => original(replaced),
                None => original(value).project(*part),
            }
        }
        _ => term.clone(),
    }
}

/// How a slice's term names its elements: by another slice that holds them. What a slice is, such as its length, stays
/// the same when its elements change.
const ELEMENTS: StorageProjection = StorageProjection::AnyElement;

/// Returns the term of a slice once its elements are those of another slice.
pub(super) fn with_elements(slice: &ExecutionCondition, elements: ExecutionCondition) -> ExecutionCondition {
    ExecutionCondition::constructed(overlay(slice).0.clone(), Arc::new([(ELEMENTS, elements)]))
}

/// Returns what a part of a term's value is.
pub(super) fn part_of(term: &ExecutionCondition, part: StorageProjection) -> ExecutionCondition {
    if part == ELEMENTS {
        let (_, parts) = overlay(term);

        return parts
            .iter()
            .find(|(written, _)| *written == part)
            .map_or(term, |(_, elements)| elements)
            .clone();
    }

    term.clone().project(part)
}

/// Returns what the element of a sequence at an index is.
pub(super) fn element_of(sequence: &ExecutionCondition, index: ExecutionCondition) -> ExecutionCondition {
    part_of(sequence, ELEMENTS).element(index)
}

/// Returns a term with the part that `parts` leads to replaced. A write to one element of a term that names its
/// elements by another slice changes that slice, so an element at any index can be the new one.
pub(super) fn with_part(
    term: &ExecutionCondition,
    parts: &[StorageProjection],
    replacement: ExecutionCondition,
) -> ExecutionCondition {
    let Some((part, rest)) = parts.split_first() else {
        return replacement;
    };

    if let StorageProjection::ElementFromStart(_) = part
        && let Some((_, elements)) = overlay(term).1.iter().find(|(written, _)| *written == ELEMENTS)
    {
        return with_elements(term, with_part(elements, parts, replacement));
    }

    let part_term = with_part(&part_of(term, *part), rest, replacement);

    ExecutionCondition::constructed(term.clone(), Arc::new([(*part, part_term)]))
}

/// Returns how a term names the part a step selects, or `None` when terms can't name it.
pub(super) fn step_component(step: &PathStep) -> Option<StorageProjection> {
    match step {
        PathStep::Part(projection) => component(projection),
        PathStep::Elements => None,
    }
}

/// Returns how a term names the part that a step of a pattern selects in a subject of type `subject`, or `None` when
/// terms can't name it. An element counted from the end is named by its position from the start, which an array of
/// known length gives.
pub(super) fn pattern_component(
    projection: PatternProjection,
    subject: TypeId,
    values: &SemanticValueStore,
) -> Option<StorageProjection> {
    let PatternProjection::ElementFromEnd(ordinal) = projection else {
        return Some(projection.into());
    };

    let TypeData::Array { length, .. } = values.type_data(subject) else {
        return None;
    };

    let length = values.constant_term_integer(*length)?.to_u64()?;
    let position = length.checked_sub(u64::from(ordinal.raw()) + 1)?;

    Some(StorageProjection::ElementFromStart(SymbolOrdinal::new(
        u32::try_from(position).ok()?,
    )))
}

/// Returns the part that has the type of what a projection selects, or `None` when terms can't name what it selects.
pub(super) fn typed_component(projection: &MirProjectionKind) -> Option<StorageProjection> {
    match projection {
        MirProjectionKind::Index(_) => Some(ELEMENTS),
        projection => component(projection),
    }
}

/// Returns how a term names the part a projection selects, or `None` when terms can't name it, or when the part depends
/// on a value.
pub(super) fn component(projection: &MirProjectionKind) -> Option<StorageProjection> {
    Some(match projection {
        MirProjectionKind::Field(MirFieldReference::Struct(field)) => StorageProjection::ProductField(*field),
        MirProjectionKind::TupleField(ordinal) => StorageProjection::TupleElement(SymbolOrdinal::new(*ordinal)),
        MirProjectionKind::ElementFromStart(ordinal) => {
            StorageProjection::ElementFromStart(SymbolOrdinal::new(*ordinal))
        }
        MirProjectionKind::ActiveUnionPayloadField { variant, field } => {
            StorageProjection::ActiveUnionPayloadField { variant: *variant, field: *field }
        }
        MirProjectionKind::NullableValue => StorageProjection::NullableValue,
        MirProjectionKind::OwnedTarget => StorageProjection::OwnedTarget,
        MirProjectionKind::Field(MirFieldReference::UnionPayload(_))
        | MirProjectionKind::Variant(_)
        | MirProjectionKind::ActiveUnionPayloadElement { .. }
        | MirProjectionKind::OwnedStorage
        | MirProjectionKind::ElementFromEnd(_)
        | MirProjectionKind::Index(_)
        | MirProjectionKind::Slice { .. }
        | MirProjectionKind::Dereference => return None,
    })
}
