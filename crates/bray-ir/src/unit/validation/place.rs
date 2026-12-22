use bray_diagnostics::DiagnosticMirValidationRule as Rule;
use bray_symbols::TypeId;

use crate::{
    MirBlock, MirBlockId, MirOperand, MirOperation, MirOperationId, MirPlace, MirProjectionKind, MirStorage,
    MirStorageId, MirStorageKind, MirUnit, MirValidationError, MirValidationSite, MirValue, MirValueId,
};

/// Validates an operand used by the operation `before`, or by the terminator of `block` when `before` is absent,
/// and returns its type.
pub(super) fn validate_operand(
    unit: &MirUnit,
    operand: &MirOperand,
    block: MirBlockId,
    before: Option<MirOperationId>,
) -> Result<TypeId, MirValidationError> {
    match operand {
        MirOperand::Value(value) => validate_value_at(unit, *value, block, before),
        MirOperand::Constant { ty, .. } | MirOperand::ConstantTerm { ty, .. } | MirOperand::Immediate { ty, .. } => {
            Ok(*ty)
        }
        MirOperand::Copy(place) | MirOperand::Move(place) => {
            validate_place(unit, place, block, before)?;

            Ok(place.ty())
        }
    }
}

pub(super) fn validate_place(
    unit: &MirUnit,
    place: &MirPlace,
    block: MirBlockId,
    before: Option<MirOperationId>,
) -> Result<(), MirValidationError> {
    let site = use_site(block, before);

    let mut expected_type = find_storage(unit, place.storage(), site)?.ty();

    for projection in place.projections() {
        if projection.source_type() != expected_type {
            return Err(site.error(Rule::ProjectionSourceType).about(place.storage()));
        }

        match projection.kind() {
            MirProjectionKind::Index(value) => {
                validate_operand(unit, value, block, before)?;
            }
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
            MirProjectionKind::OwnedTarget => {
                panic!("{place:?} reaches an owned target, which only an addressed place and a borrow name")
            }
        }

        expected_type = projection.result_type();
    }

    if expected_type != place.ty() {
        return Err(site.error(Rule::PlaceType).about(place.storage()));
    }

    Ok(())
}

pub(super) fn validate_storage_kind(
    unit: &MirUnit,
    storage: MirStorageId,
    expected: MirStorageKind,
    site: MirValidationSite,
) -> Result<(), MirValidationError> {
    if *find_storage(unit, storage, site)?.kind() != expected {
        return Err(site.error(Rule::StorageKindMismatch).about(storage));
    }

    Ok(())
}

fn validate_value_at(
    unit: &MirUnit,
    value: MirValueId,
    block: MirBlockId,
    before: Option<MirOperationId>,
) -> Result<TypeId, MirValidationError> {
    let site = use_site(block, before);

    let value_data = find_value(unit, value, site)?;

    match value_data.origin() {
        crate::MirValueOrigin::BlockParameter(owner) => {
            if owner != block {
                return Err(site.error(Rule::ValueOutsideBlock).about(value));
            }
        }
        crate::MirValueOrigin::Operation(operation) => {
            if !find_block(unit, block, site)?.operations().contains(&operation) {
                return Err(site.error(Rule::ValueOutsideBlock).about(value));
            }

            if before.is_some_and(|before| operation.to_index() >= before.to_index()) {
                return Err(site.error(Rule::ValueUsedBeforeDefinition).about(value));
            }
        }
    }

    Ok(value_data.ty())
}

/// Returns the site that uses an operand: the operation `before`, or the terminator of `block`.
pub(super) fn use_site(block: MirBlockId, before: Option<MirOperationId>) -> MirValidationSite {
    before.map_or(MirValidationSite::Terminator(block), MirValidationSite::Operation)
}

pub(super) fn find_block(
    unit: &MirUnit,
    block: MirBlockId,
    site: MirValidationSite,
) -> Result<&MirBlock, MirValidationError> {
    unit.block(block).ok_or_else(|| site.error(Rule::UnknownBlock).about(block))
}

pub(super) fn find_operation(
    unit: &MirUnit,
    operation: MirOperationId,
    site: MirValidationSite,
) -> Result<&MirOperation, MirValidationError> {
    unit.operation(operation)
        .ok_or_else(|| site.error(Rule::UnknownOperation).about(operation))
}

pub(super) fn find_storage(
    unit: &MirUnit,
    storage: MirStorageId,
    site: MirValidationSite,
) -> Result<&MirStorage, MirValidationError> {
    unit.storage(storage)
        .ok_or_else(|| site.error(Rule::UnknownStorage).about(storage))
}

pub(super) fn find_value(
    unit: &MirUnit,
    value: MirValueId,
    site: MirValidationSite,
) -> Result<&MirValue, MirValidationError> {
    unit.value(value).ok_or_else(|| site.error(Rule::UnknownValue).about(value))
}
