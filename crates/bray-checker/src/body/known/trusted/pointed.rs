//! Finds what the terms of a body say about the memory of its pointers and its values.

use bray_bound_tree::{CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    MirMemoryOperation, MirOperand, MirOperationKind, MirPlace, MirProjectionKind, MirValueId, MirValueOrigin,
};
use bray_symbols::{BorrowKind, TypeData};

use super::model::TrustedConditions;
use crate::body::dataflow::BodyLocation;
use crate::body::known::changes::makes_pointer;
use crate::body::known::origins::Extent;
use crate::body::known::pointed::{MemoryOwner, OwnPart, PointedMemory};
use crate::body::promises::only_value;
use crate::body::terms::BodyValueName;
use crate::execution_guarantees::parts::{follow, overlay};
use crate::{ExecutionCondition, ExecutionConditionKind};

impl TrustedConditions<'_, '_> {
    /// Returns what the body knows about the memory that a pointer or a reference leads into.
    pub(super) fn pointed_memory(&self, pointer: &ExecutionCondition) -> PointedMemory {
        let mut memory = PointedMemory::default();

        // Only what types require of values speaks of the memory that values own.
        let mut next = self.premises.clauses.require_trusted_of_values().then(|| pointer.clone());

        while let Some(pointer) = next.take().filter(|pointer| !memory.pointers.contains(pointer)) {
            let extent = Extent { pointer: pointer.clone(), count: None };
            let mut value = &pointer;

            while let Some((_, holder)) = step_out(value) {
                if self.requires_ownership(holder, &extent) {
                    memory.owners.extend(self.own_part(holder));
                }

                value = holder;
            }

            next = self.made_from(&pointer, &mut memory.owners);
            memory.pointers.push(pointer);
        }

        memory
    }

    /// Returns what the body knows about a value that owns memory.
    pub(super) fn memory_owner(&self, value: &ExecutionCondition) -> MemoryOwner {
        MemoryOwner {
            part: self.own_part(value),
            around: self
                .around(value)
                .map_or_else(Vec::new, |pointer| self.pointed_memory(&pointer).pointers),
        }
    }

    /// Returns the pointer or the reference that the body made a pointer from, so that both lead into the same memory.
    /// Adds the value that owns the memory when the pointer comes from that value itself.
    fn made_from(&self, pointer: &ExecutionCondition, owners: &mut Vec<OwnPart>) -> Option<ExecutionCondition> {
        let ExecutionConditionKind::BodyValue(name, _) = pointer.kind() else {
            return None;
        };

        let value = match name {
            BodyValueName::Reborrow(operation) | BodyValueName::ReborrowAddress(operation) => {
                let place = self.premises.terms.borrowed_place(*operation);

                return self.reference_to(BodyLocation::Operation(*operation), place);
            }
            BodyValueName::Value(value) => *value,
            _ => return None,
        };

        let (location, memory) = self.memory_operation(value)?;

        match memory.kind() {
            CheckedMemoryOperationKind::RawBufferPointer
            | CheckedMemoryOperationKind::RawBufferInitializedSlice
            | CheckedMemoryOperationKind::RawBufferInitializedSliceMut
            | CheckedMemoryOperationKind::RawBufferSparePointer { .. } => {
                owners.extend(self.own_part(&self.premises.terms.observed_at(location, &memory.operands()[0])));

                None
            }
            kind if makes_pointer(kind) => self.pointer(location, &memory.operands()[0]),
            // The first operand only says how long the borrow may last.
            CheckedMemoryOperationKind::BorrowFrom { .. } | CheckedMemoryOperationKind::BorrowRangeFrom { .. } => {
                self.pointer(location, &memory.operands()[1])
            }
            _ => None,
        }
    }

    /// Returns the term of a pointer or a reference in an operand, when it says where the operand leads.
    fn pointer(&self, location: BodyLocation, operand: &MirOperand) -> Option<ExecutionCondition> {
        let unit = self.premises.unit;

        let value = match operand {
            MirOperand::Value(value) => Some(*value),
            MirOperand::Move(place) if place.projections().is_empty() => only_value(unit, place.storage()),
            _ => None,
        };

        // The term of a borrow can say what the borrowed place holds instead of where it is.
        if let Some(value) = value
            && let MirValueOrigin::Operation(operation) = unit.value(value)?.origin()
            && let MirOperationKind::Borrow { place, .. } = self.premises.operation(operation).kind()
        {
            return self.reference_to(BodyLocation::Operation(operation), place);
        }

        let term = self.premises.terms.operand_at(location, operand);
        let is_borrow = self.origins.borrow_kind(unit.operand_type(operand)?).is_some();

        (!is_borrow || matches!(term.kind(), ExecutionConditionKind::BodyValue(..))).then_some(term)
    }

    /// Returns the last pointer or reference on the way to a place. A place of the body itself has none.
    fn reference_to(&self, location: BodyLocation, place: &MirPlace) -> Option<ExecutionCondition> {
        let projections = place.projections();

        let last = projections
            .iter()
            .rposition(|projection| *projection.kind() == MirProjectionKind::Dereference)?;

        let ty = projections[last].source_type();

        // What a value owns through an indirection lies in memory of its own.
        if matches!(self.premises.constants.type_data(ty), TypeData::OwnedIndirection { .. }) {
            return None;
        }

        let reference = MirPlace::new(place.storage(), projections[..last].iter().cloned(), ty);

        self.pointer(location, &MirOperand::Copy(reference))
    }

    /// Returns a pointer or a reference to memory that a value lay in, directly or in what another value there owns.
    fn around(&self, value: &ExecutionCondition) -> Option<ExecutionCondition> {
        let types = self.premises.groups.types();
        let mut value = value;

        loop {
            if types.type_of(value).is_some_and(|ty| self.origins.borrow_kind(ty).is_some()) {
                return Some(value.clone());
            }

            match step_out(value) {
                Some((_, holder)) => value = holder,
                None => break,
            }
        }

        let ExecutionConditionKind::BodyValue(BodyValueName::Value(value), _) = overlay(value).0.kind() else {
            return None;
        };

        // A value that the body moved out of memory lay there.
        let (location, memory) = self.memory_operation(*value)?;

        memory.kind().moving_read_type()?;

        self.pointer(location, &memory.operands()[0])
    }

    /// Returns which part of a name's value a value is, unless other names can lead to it too.
    fn own_part(&self, value: &ExecutionCondition) -> Option<OwnPart> {
        let types = self.premises.groups.types();
        let named = self.before_merges(value);
        let mut steps = Vec::new();
        let mut value = &named;

        loop {
            if self.origins.borrow_kind(types.type_of(value)?) == Some(BorrowKind::Shared) {
                return None;
            }

            let Some((step, holder)) = step_out(value) else {
                break;
            };

            steps.push(step);
            value = holder;
        }

        steps.reverse();

        let ExecutionConditionKind::BodyValue(root, _) = overlay(value).0.kind() else {
            return None;
        };

        let storage = match root {
            BodyValueName::Entry(path) | BodyValueName::Written(_, path) | BodyValueName::Joined(_, path) => {
                let paths = self.premises.facts.move_paths();

                Some(paths.root(paths.place(self.premises.unit.unit(), *path).storage()))
            }
            _ => None,
        };

        Some(OwnPart { root: *root, storage, steps })
    }

    /// Returns the name that a value had before paths met, when it is the same value on each of the paths.
    fn before_merges(&self, value: &ExecutionCondition) -> ExecutionCondition {
        let mut value = value.clone();
        let mut seen = Vec::new();

        while !seen.contains(&value) {
            let mut path = Vec::new();
            let mut root = &value;

            while let ExecutionConditionKind::Projection(step, holder) = root.kind() {
                path.push(*step);
                root = holder;
            }

            path.reverse();

            let edges = match root.kind() {
                ExecutionConditionKind::BodyValue(BodyValueName::Joined(block, _), _) => self.origins.merge(*block),
                _ => None,
            };

            let mut before = edges
                .into_iter()
                .flatten()
                .flat_map(|(_, met)| met)
                .filter(|(name, _)| name == root)
                .map(|(_, held)| follow(held, &path))
                // A path that comes around a loop can bring the same value back.
                .filter(|held| *held != value)
                .collect::<Vec<_>>();

            before.dedup();

            let next = match before.as_slice() {
                [single] => single.clone(),
                _ => break,
            };

            seen.push(std::mem::replace(&mut value, next));
        }

        value
    }

    /// Returns the raw memory operation that a value results from, and where it is.
    fn memory_operation(&self, value: MirValueId) -> Option<(BodyLocation, &MirMemoryOperation)> {
        let MirValueOrigin::Operation(operation) = self.premises.unit.value(value)?.origin() else {
            return None;
        };

        match self.premises.operation(operation).kind() {
            MirOperationKind::Memory(memory) => Some((BodyLocation::Operation(operation), memory)),
            _ => None,
        }
    }
}

/// Returns the value that a value is a part of, with the step to the part.
fn step_out(value: &ExecutionCondition) -> Option<(StorageProjection, &ExecutionCondition)> {
    match overlay(value).0.kind() {
        ExecutionConditionKind::Projection(step, holder) => Some((*step, holder)),
        ExecutionConditionKind::Element(holder, _) => Some((StorageProjection::AnyElement, holder)),
        _ => None,
    }
}
