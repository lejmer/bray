use crate::{
    MirOperand, MirOperationId, MirPlace, MirProjectionKind, MirStorage, MirStorageId, MirStorageKind, MirUnit,
    MirValueId,
};

pub(super) fn validate_operand(
    unit: &MirUnit,
    operand: &MirOperand,
    block: crate::MirBlockId,
    before: Option<MirOperationId>,
) -> Option<()> {
    match operand {
        MirOperand::Value(value) => validate_value_at(unit, *value, block, before),
        MirOperand::Constant { .. } | MirOperand::ConstantTerm { .. } | MirOperand::Immediate { .. } => Some(()),
        MirOperand::Copy(place) | MirOperand::Move(place) => validate_place(unit, place, block, before),
    }
}

pub(super) fn validate_place(
    unit: &MirUnit,
    place: &MirPlace,
    block: crate::MirBlockId,
    before: Option<MirOperationId>,
) -> Option<()> {
    validate_storage(unit, place.storage())?;

    let storage = unit.storage(place.storage())?;

    let mut expected_type = storage.ty();

    for projection in place.projections() {
        if projection.source_type() != expected_type {
            return None;
        }

        match projection.kind() {
            MirProjectionKind::Index(value) => validate_operand(unit, value, block, before)?,
            MirProjectionKind::Slice { start, end } => {
                if let Some(value) = start {
                    validate_operand(unit, value, block, before)?;
                }

                if let Some(value) = end {
                    validate_operand(unit, value, block, before)?;
                }
            }
            MirProjectionKind::Dereference
            | MirProjectionKind::Field(_)
            | MirProjectionKind::TupleField(_)
            | MirProjectionKind::ElementFromStart(_)
            | MirProjectionKind::ElementFromEnd(_)
            | MirProjectionKind::Variant(_)
            | MirProjectionKind::ActiveUnionPayloadField { .. }
            | MirProjectionKind::ActiveUnionPayloadElement { .. }
            | MirProjectionKind::NullableValue
            | MirProjectionKind::OwnedStorage => {}
        }

        expected_type = projection.result_type();
    }

    if expected_type != place.ty() {
        return None;
    }

    Some(())
}

fn validate_storage(unit: &MirUnit, storage: MirStorageId) -> Option<()> {
    unit.storage(storage)?;

    Some(())
}

pub(super) fn validate_storage_kind(unit: &MirUnit, storage: MirStorageId, expected: MirStorageKind) -> Option<()> {
    validate_storage(unit, storage)?;

    if unit.storage(storage).map(MirStorage::kind) != Some(&expected) {
        return None;
    }

    Some(())
}

pub(super) fn validate_place_storage_kind(unit: &MirUnit, place: &MirPlace, expected: MirStorageKind) -> Option<()> {
    validate_storage_kind(unit, place.storage(), expected)
}

pub(super) fn validate_value(unit: &MirUnit, value: MirValueId) -> Option<()> {
    unit.value(value)?;

    Some(())
}

fn validate_value_at(
    unit: &MirUnit,
    value: MirValueId,
    block: crate::MirBlockId,
    before: Option<MirOperationId>,
) -> Option<()> {
    validate_value(unit, value)?;

    let value_data = unit.value(value)?;

    let valid = match value_data.origin() {
        crate::MirValueOrigin::BlockParameter(owner) => owner == block,
        crate::MirValueOrigin::Operation(operation) => {
            let owner = unit.block(block).is_some_and(|block| block.operations().contains(&operation));

            let ordered = before.is_none_or(|before| operation.to_index() < before.to_index());

            owner && ordered
        }
    };

    if !valid {
        return None;
    }

    Some(())
}
