use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{
    MirOperand, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection, MirStorageId, MirUnit, MirValueId,
    MirValueOrigin,
};
use hashbrown::{HashMap, HashSet};

use crate::flow::dataflow::body_operation;
use crate::flow::terms::BodyValueName;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// The values that the temporaries of a body hand on, each to the one operation that takes it out again.
pub(super) struct HandedOn(HashMap<MirStorageId, MirValueId>);

impl HandedOn {
    pub(super) fn new(unit: &MirUnit) -> Self {
        // A temporary that has any other effect than one store and one move doesn't only hand its value on.
        let mut effects = HashMap::<MirStorageId, (u32, u32, u32)>::new();

        let mut count = |storage, projections: &[MirProjection], effect| {
            let (stores, moves, others) = effects.entry(storage).or_default();

            match effect {
                MirPlaceEffect::Initialize if projections.is_empty() => *stores += 1,
                MirPlaceEffect::Move if projections.is_empty() => *moves += 1,
                _ => *others += 1,
            }
        };

        for (_, operation) in unit.operations_with_ids() {
            operation.kind().for_each_place_effect(&mut count);
        }

        for block in unit.blocks() {
            let terminator = block.terminator().kind();

            terminator.for_each_place_effect(&mut count);
            terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut count));
        }

        let handed_on = unit.operations_with_ids().filter_map(|(_, operation)| match operation.kind() {
            MirOperationKind::Store { destination, value: MirOperand::Value(value), .. } => {
                let storage = destination.storage();

                (effects.get(&storage) == Some(&(1, 1, 0))).then_some((storage, *value))
            }
            _ => None,
        });

        Self(handed_on.collect())
    }

    /// Returns the value that an operand is, also when a temporary hands it on.
    fn value(&self, operand: &MirOperand) -> Option<MirValueId> {
        match operand {
            MirOperand::Value(value) => Some(*value),
            MirOperand::Move(place) if place.projections().is_empty() => self.0.get(&place.storage()).copied(),
            _ => None,
        }
    }

    /// Returns the borrow whose place a pointer was made to address, when it isn't a place that the body itself names.
    ///
    /// Terms have no name for the address of an element, because its index may change. The pointer still leads back to
    /// the operation that made it.
    pub(super) fn addressed_borrow(&self, unit: &MirUnit, pointer: &ExecutionCondition) -> Option<MirOperationId> {
        let made_by = |value: MirValueId| match unit.value(value)?.origin() {
            MirValueOrigin::Operation(operation) => Some(operation),
            MirValueOrigin::BlockParameter(_) => None,
        };

        let ExecutionConditionKind::BodyValue(name, _) = pointer.kind() else {
            return None;
        };

        let address = match *name {
            BodyValueName::ReborrowAddress(borrow) => return Some(borrow),
            BodyValueName::Value(value) => made_by(value)?,
            _ => return None,
        };

        let MirOperationKind::Memory(memory) = body_operation(unit, address).kind() else {
            return None;
        };

        if !matches!(memory.kind(), CheckedMemoryOperationKind::Address { .. }) {
            return None;
        }

        made_by(self.value(&memory.operands()[0])?)
            .filter(|borrow| matches!(body_operation(unit, *borrow).kind(), MirOperationKind::Borrow { .. }))
    }

    /// Returns the borrows whose only use is to give a raw write its address.
    pub(super) fn address_only_borrows(&self, unit: &MirUnit) -> HashSet<MirOperationId> {
        let mut uses = HashMap::<MirValueId, Vec<Option<(MirOperationId, usize)>>>::new();

        for (id, operation) in unit.operations_with_ids() {
            // The operation that takes the value out of the temporary is the use.
            if let MirOperationKind::Store { destination, .. } = operation.kind()
                && self.0.contains_key(&destination.storage())
            {
                continue;
            }

            let mut position = 0;

            operation.kind().for_each_operand(|operand| {
                if let Some(value) = self.value(operand) {
                    uses.entry(value).or_default().push(Some((id, position)));
                }

                position += 1;
            });
        }

        for block in unit.blocks() {
            let mut other = |operand: &MirOperand| {
                if let Some(value) = self.value(operand) {
                    uses.entry(value).or_default().push(None);
                }
            };

            let terminator = block.terminator().kind();

            terminator.for_each_input(&mut other);
            terminator.for_each_successor_edge(|successor| successor.arguments().iter().for_each(&mut other));
        }

        let only_use = |id: MirOperationId, is_expected: fn(&CheckedMemoryOperationKind) -> bool| {
            let result = body_operation(unit, id).result()?;

            let [Some((user, 0))] = uses.get(&result)?.as_slice() else {
                return None;
            };

            match body_operation(unit, *user).kind() {
                MirOperationKind::Memory(memory) if is_expected(memory.kind()) => Some(*user),
                _ => None,
            }
        };

        unit.operations_with_ids()
            .filter(|(_, operation)| matches!(operation.kind(), MirOperationKind::Borrow { .. }))
            .filter(|(id, _)| {
                only_use(*id, |kind| matches!(kind, CheckedMemoryOperationKind::Address { .. }))
                    .and_then(|address| only_use(address, CheckedMemoryOperationKind::is_raw_write))
                    .is_some()
            })
            .map(|(id, _)| id)
            .collect()
    }
}
