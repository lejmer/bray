use std::collections::HashMap;

use bray_bound_tree::{CheckedMemoryOperationKind, MemoryOffsetUnit};
use bray_ir::{
    MirMemoryOperation, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirProjection,
    MirProjectionKind, MirStorageId, MirValueId,
};
use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::analysis::{TermAnalysis, TermState};
use super::indices::indices;
use super::names::{BodyValueName, body_value, borrow_name};
use super::supports::{is_mutable_input, is_whole};
use crate::flow::loans::is_behind_reference;
use crate::flow::paths::MovePathId;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What the borrows that were already followed stand for.
pub(super) type Followed = HashMap<BodyValueName, ExecutionCondition>;

/// Whether a term is a borrow or has one inside it.
pub(super) fn leads_to_borrow(term: &ExecutionCondition) -> bool {
    borrow_name(term).is_some()
        || match term.kind() {
            ExecutionConditionKind::Present(held) => leads_to_borrow(held),
            ExecutionConditionKind::Constructed(base, parts) => {
                leads_to_borrow(base) || parts.iter().any(|(_, held)| leads_to_borrow(held))
            }
            ExecutionConditionKind::Updated { sequence, element, .. } => {
                leads_to_borrow(sequence) || leads_to_borrow(element)
            }
            _ => false,
        }
}

/// Returns a term with other terms for the borrows in it.
pub(super) fn map_borrows(
    term: ExecutionCondition,
    map: &mut dyn FnMut(BodyValueName, &ExecutionCondition) -> ExecutionCondition,
) -> ExecutionCondition {
    if let Some(borrow) = borrow_name(&term) {
        return map(borrow, &term);
    }

    match term.kind() {
        ExecutionConditionKind::Present(held) if leads_to_borrow(held) => {
            map_borrows(held.as_ref().clone(), map).present()
        }
        ExecutionConditionKind::Constructed(base, parts) if leads_to_borrow(&term) => {
            let parts = parts
                .iter()
                .map(|(part, held)| (*part, map_borrows(held.clone(), map)))
                .collect();

            ExecutionCondition::constructed(map_borrows(base.as_ref().clone(), map), parts)
        }
        ExecutionConditionKind::Updated { sequence, index, element } if leads_to_borrow(&term) => {
            let sequence = map_borrows(sequence.as_ref().clone(), map);
            let element = map_borrows(element.as_ref().clone(), map);

            sequence.updated(index.as_ref().clone(), element)
        }
        _ => term,
    }
}

impl<'body> TermAnalysis<'body> {
    /// Returns what a contract says of an input with a term: what the input holds, where each borrow, also one inside the
    /// input, stands for what the borrowed place holds in `state`.
    pub(super) fn observed(&self, state: &TermState, term: ExecutionCondition) -> ExecutionCondition {
        self.follow(state, term, &mut Followed::new())
    }

    /// Returns the term of a value as others may read it. Only a term of the body itself has a borrow inside it, because
    /// what that stands for changes with the borrowed place.
    pub(super) fn without_inner_borrows(&self, state: &TermState, term: ExecutionCondition) -> ExecutionCondition {
        if borrow_name(&term).is_some() {
            term
        } else {
            self.observed(state, term)
        }
    }

    /// Returns a term in which each borrow stands for what the borrowed place holds in `state`.
    pub(super) fn follow(
        &self,
        state: &TermState,
        term: ExecutionCondition,
        followed: &mut Followed,
    ) -> ExecutionCondition {
        map_borrows(term, &mut |borrow, _| self.reached_through(state, borrow, followed))
    }

    /// Returns what the place that a borrow names holds in `state`.
    fn reached_through(&self, state: &TermState, borrow: BodyValueName, followed: &mut Followed) -> ExecutionCondition {
        // Only a body with borrow errors can have a value that leads back to itself.
        if let Some(held) = followed.get(&borrow) {
            return held.clone();
        }

        followed.insert(borrow, ExecutionCondition::unknown());

        let held = match borrow {
            // The term of an input stands for what the input leads to.
            BodyValueName::Borrow(path) | BodyValueName::MovedInput(path) => self.read(state, path),
            BodyValueName::Reborrow(operation) => self
                .place_through(state, self.borrowed_place(operation), followed)
                .expect("terms can name a place that a term borrows"),
            _ => unreachable!("only a borrow names a place"),
        };

        let held = self.follow(state, held, followed);

        followed.insert(borrow, held.clone());

        held
    }

    /// Whether an operand is a borrow.
    pub(super) fn is_borrow(&self, operand: &MirOperand) -> bool {
        let ty = self.unit.operand_type(operand).expect("an operand belongs to its body");

        matches!(self.constants.type_data(ty), TypeData::Borrow { .. })
    }

    fn is_mutable_borrow(&self, ty: TypeId) -> bool {
        matches!(self.constants.type_data(ty), TypeData::Borrow { kind: BorrowKind::Mutable, .. })
    }

    /// Returns the term of a borrow of a place that terms can name. A raw pointer to the place isn't a borrow of it.
    pub(super) fn borrow(
        &self,
        state: &TermState,
        operation: MirOperationId,
        place: &MirPlace,
        result: MirValueId,
    ) -> Option<ExecutionCondition> {
        let ty = self.value_type(result);

        if !matches!(self.constants.type_data(ty), TypeData::Borrow { .. }) {
            return None;
        }

        // Without a name, the term of the borrow itself says what the code changed.
        if self
            .body
            .loans
            .created_by(result)
            .is_some_and(|loan| self.reach().is_unclear(loan))
        {
            return self.place(state, place).filter(|held| !held.is_unknown());
        }

        let paths = self.facts.move_paths();

        if let Some(path) = paths.exact(place.storage(), place.projections()) {
            return Some(body_value(BodyValueName::Borrow(path), ty));
        }

        let (storage, projections) = paths.named(place.storage(), place.projections());

        // A borrow through a reference that holds a borrow of a place of the body borrows that place, whatever later
        // happens to the reference.
        if let Some(path) = self.through_borrow(state, storage, &projections) {
            return Some(body_value(BodyValueName::Borrow(path), ty));
        }

        let held = self.place(state, place).filter(|held| !held.is_unknown())?;

        let is_named = indices(&projections).all(|index| self.is_mutable_borrow(ty) && is_whole(index));

        Some(if is_named {
            body_value(BodyValueName::Reborrow(operation), ty)
        } else {
            held
        })
    }

    /// Returns the place that an operation of the body borrows.
    pub(super) fn borrowed_place(&self, operation: MirOperationId) -> &'body MirPlace {
        match self.unit.operation(operation).map(MirOperation::kind) {
            Some(MirOperationKind::Borrow { place, .. }) => place,
            _ => panic!("{operation:?} borrows a place of its body"),
        }
    }

    /// Returns the path of the place behind the references on the way to a place, when each of them holds a borrow of a
    /// place of the body and nothing on the way past the first one is chosen at run time.
    fn through_borrow(
        &self,
        state: &TermState,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) -> Option<MovePathId> {
        let at = projections
            .iter()
            .position(|projection| *projection.kind() == MirProjectionKind::Dereference)?;

        let reference = MirPlace::new(storage, projections[..at].iter().cloned(), projections[at].source_type());

        let Some(BodyValueName::Borrow(path)) = borrow_name(&self.place(state, &reference)?) else {
            return None;
        };

        let paths = self.facts.move_paths();
        let referent = paths.place(self.unit.unit(), path);

        let rest = referent
            .projections()
            .iter()
            .chain(&projections[at + 1..])
            .cloned()
            .collect::<Vec<_>>();

        // A path never leads through a reference, so each round leaves one less.
        if is_behind_reference(&rest) {
            self.through_borrow(state, referent.storage(), &rest)
        } else {
            paths.registered(referent.storage(), &rest)
        }
    }

    /// Returns the term of the mutable borrow that moves out of a whole input. The input keeps the term of what the borrow
    /// leads to, so that the body still knows it wherever the borrow goes.
    pub(super) fn moved_input(&self, place: &MirPlace, held: &ExecutionCondition) -> Option<ExecutionCondition> {
        let paths = self.facts.move_paths();

        let (storage, projections) = paths.named(place.storage(), place.projections());

        let is_input = projections.is_empty() && is_mutable_input(self.unit, self.constants, storage);

        (is_input && borrow_name(held).is_none() && !self.reach().is_unclear_input(&self.body.loans, storage))
            .then(|| body_value(BodyValueName::MovedInput(paths.root(storage)), place.ty()))
    }

    /// Returns the term of a raw pointer made from a borrow of a place that terms can name, or from another pointer to
    /// the same address. A raw read through such a pointer copies or moves the value that the place holds.
    pub(super) fn address(
        &self,
        state: &TermState,
        memory: &MirMemoryOperation,
        result: MirValueId,
    ) -> Option<ExecutionCondition> {
        let keeps_address = match memory.kind() {
            CheckedMemoryOperationKind::Address { .. } => false,
            CheckedMemoryOperationKind::ByteAddress { .. } | CheckedMemoryOperationKind::Reinterpret { .. } => true,
            CheckedMemoryOperationKind::Read { .. } => {
                return self.place(state, &self.addressed(state, &memory.operands()[0])?);
            }
            CheckedMemoryOperationKind::Offset { unit: MemoryOffsetUnit::Element, .. } => {
                let [pointer, count] = memory.operands() else {
                    panic!("an offset takes a pointer and a count: {memory:?}");
                };

                return Some(self.operand(state, pointer).offset(self.operand(state, count)));
            }
            _ => return None,
        };

        let operand = self.operand(state, &memory.operands()[0]);

        if keeps_address {
            return Some(operand);
        }

        let name = match borrow_name(&operand)? {
            BodyValueName::Borrow(path) => BodyValueName::Address(path),
            // The address of an element stays the same when the body changes the index that chose it.
            BodyValueName::Reborrow(operation)
                if indices(self.borrowed_place(operation).projections()).next().is_none() =>
            {
                BodyValueName::ReborrowAddress(operation)
            }
            _ => return None,
        };

        Some(body_value(name, self.value_type(result)))
    }

    /// Returns the name of a raw pointer that still has the type of the place whose address it is.
    pub(super) fn address_name(&self, state: &TermState, pointer: &MirOperand) -> Option<BodyValueName> {
        match *self.operand(state, pointer).kind() {
            ExecutionConditionKind::BodyValue(name, ty) if self.unit.operand_type(pointer) == Some(ty) => Some(name),
            _ => None,
        }
    }

    /// Returns the place that a raw write stores into, when the body knows it, with the term of the stored value.
    pub(super) fn raw_write(
        &self,
        state: &TermState,
        operation: &MirOperationKind,
    ) -> Option<(MirPlace, ExecutionCondition)> {
        let MirOperationKind::Memory(memory) = operation else {
            return None;
        };

        // Something else can change volatile storage, so what the body writes there needn't stay.
        let (CheckedMemoryOperationKind::Write { .. }, [pointer, value]) = (memory.kind(), memory.operands()) else {
            return None;
        };

        Some((self.addressed(state, pointer)?, self.operand(state, value)))
    }

    /// Returns the place of the body that a raw pointer addresses, when it still has the type of that place.
    pub(super) fn addressed(&self, state: &TermState, pointer: &MirOperand) -> Option<MirPlace> {
        match self.address_name(state, pointer)? {
            BodyValueName::Address(path) => Some(self.facts.move_paths().place(self.unit.unit(), path)),
            BodyValueName::ReborrowAddress(operation) => Some(self.borrowed_place(operation).clone()),
            _ => None,
        }
    }

    /// Whether code that gets an operand can change what a reference in it reaches.
    pub(super) fn refers(&self, operand: &MirOperand) -> bool {
        let ty = match operand {
            MirOperand::Value(value) => self.value_type(*value),
            operand => operand.explicit_type().expect("only a value keeps its type elsewhere"),
        };

        !matches!(self.constants.type_data(ty), TypeData::Borrow { kind: BorrowKind::Shared, .. })
            && self.body.loans.carries_references(ty)
    }
}
