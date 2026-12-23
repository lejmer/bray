use bray_bound_tree::{PatternProjection, StorageProjection};
use bray_ir::{MirFieldReference, MirProjectionKind};
use bray_symbols::{SemanticValueStore, SymbolOrdinal, TypeData, TypeId};

use super::paths::PathStep;
use crate::execution_guarantees::parts::ELEMENTS;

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
