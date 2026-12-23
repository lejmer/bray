use std::collections::BTreeSet;

use bray_bound_tree::CheckedMemoryOperationKind as Kind;
use bray_ir::{
    MirMemoryOperation, MirOperand, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection, MirProjectionKind,
    MirStorageId,
};
use bray_symbols::{BorrowKind, TypeId};

use super::storage::Isolations;
use crate::flow::dataflow::BodyLocation;
use crate::flow::known::operations::ContractCall;
use crate::flow::loans::{EndChanges, is_behind_reference};

impl Isolations<'_, '_> {
    /// Whether terms show each borrow that the body or another thread may have stored, up to a location, in what a value
    /// of a type leads to.
    pub(super) fn shows_borrows(&self, location: BodyLocation, ty: TypeId) -> bool {
        let rules = &self.loans().rules;

        let is_open = |ty| (rules.guards_borrows)(ty) || (rules.changes_shared)(ty) && (rules.leads_to_pointers)(ty);

        // Another thread can use what a shared borrow leads to.
        let is_hidden = is_open(ty)
            && !(self.leads_only_here(ty)
                && !self.hands_over(location, &|ty| is_open(ty) || (rules.leads_to_borrows)(ty)));

        !is_hidden && !((rules.leads_to_raw_borrows)(ty) && self.stores_raw_borrows(location))
    }

    /// Whether a type is an exclusive borrow of a value whose open storage lies behind no shared borrow, so that nothing
    /// else can change that storage.
    pub(super) fn leads_only_here(&self, ty: TypeId) -> bool {
        self.is_exclusive_borrow(ty) && !(self.loans().rules.shares_open_storage)(ty)
    }

    /// Whether the body may have changed, up to a location, something that a reference or a raw pointer leads to and whose
    /// type `is_relevant` accepts.
    pub(super) fn changes_targets(&self, location: BodyLocation, is_relevant: &dyn Fn(TypeId) -> bool) -> bool {
        self.may_run(location, |operation| self.changes_behind(operation, |_, ty, _| is_relevant(ty)))
            || self.hands_over(location, &|ty| self.loans().carries_borrows(ty))
    }

    /// Whether the body itself may have replaced, up to a location, a value that owns memory behind a reference or a raw
    /// pointer. What a call replaces gets another term, also when it contains the same.
    pub(super) fn replaces_owned(&self, location: BodyLocation) -> bool {
        let owns_memory = |ty| (self.loans().rules.end_changes)(ty) != EndChanges::Nothing;

        self.may_run(location, |operation| {
            self.changes_behind(operation, |_, ty, effect| {
                !matches!(effect, MirPlaceEffect::Borrow(_)) && owns_memory(ty)
            })
        })
    }

    /// Whether the body may have given code or memory that loans don't follow an address in some storage of the body, up
    /// to a location.
    pub(super) fn gives_address_of(&self, location: BodyLocation, storage: MirStorageId) -> bool {
        let leads_there = |operation, operand: &MirOperand| {
            self.names
                .may_reach(BodyLocation::Operation(operation), Some(operand), self.paths)
                .into_iter()
                .any(|loan| self.loans().loan(loan).place().storage() == storage)
        };

        self.may_run(location, |operation| {
            let kind = self.premises.operation(operation).kind();
            let mut gives = false;

            // The end of a value can run a destructor.
            if let Some(ended) = kind.ended_place().filter(|_| !self.premises.terms.is_idle(operation)) {
                gives = self.loans().carries_borrows(ended.ty())
                    && leads_there(operation, &MirOperand::Move(ended.clone()));
            }

            if self.hands_operands_over(operation) || self.changes_behind(operation, |_, _, _| true) {
                kind.for_each_operand(|operand| {
                    gives =
                        gives || self.loans().carries_borrows(self.type_of(operand)) && leads_there(operation, operand);
                });
            }

            gives
        })
    }

    /// Whether the body may have given code outside the program a raw pointer up to a location, or stored one behind a
    /// reference or a raw pointer, which can lead outside.
    pub(super) fn publishes_pointers(&self, location: BodyLocation) -> bool {
        let leads_to_pointers = self.loans().rules.leads_to_pointers;

        self.publishes(location, leads_to_pointers, leads_to_pointers)
    }

    /// Whether the body may have put a borrow that it got from elsewhere where code outside the program can find it, up to
    /// a location. The loans don't tell where such a borrow leads. Code that is only lent a borrow can't keep it outside.
    pub(super) fn publishes_borrows(&self, location: BodyLocation) -> bool {
        let carries_borrows = |ty| self.loans().carries_borrows(ty);

        self.publishes(location, carries_borrows, |ty| {
            carries_borrows(self.target_type(ty).unwrap_or(ty))
        })
    }

    /// Whether the body may have stored a value whose type `is_stored` accepts behind a reference, which can lead outside,
    /// or given one whose type `is_given` accepts to code that can change what lies outside.
    fn publishes(
        &self,
        location: BodyLocation,
        is_stored: impl Fn(TypeId) -> bool,
        is_given: impl Fn(TypeId) -> bool,
    ) -> bool {
        self.may_run(location, |operation| {
            self.changes_behind(operation, |_, ty, _| is_stored(ty))
                || self.premises.terms.other_code(operation).includes_external()
                    && self.given_types(operation).any(&is_given)
        })
    }

    /// Whether the body may have stored a borrow in memory that a raw pointer addresses when it gets to a location, itself
    /// or through a call. Code outside the program can own such memory, so it needs nothing from the body for that.
    fn stores_raw_borrows(&self, location: BodyLocation) -> bool {
        self.may_run(location, |operation| {
            self.changes_behind(operation, |projections, ty, _| {
                self.is_raw(projections) && self.loans().carries_borrows(ty)
            })
        }) || self.may_run(location, |operation| {
            self.premises.terms.other_code(operation).includes_external()
        }) || self.hands_over(location, self.loans().rules.leads_to_raw_borrows)
    }

    /// Whether other code may have got a value of such a type up to a location, or an operation that stores it in raw
    /// memory.
    fn hands_over(&self, location: BodyLocation, is_given: &dyn Fn(TypeId) -> bool) -> bool {
        self.may_run(location, |operation| self.given_types(operation).any(is_given))
    }

    /// Whether an operation changes a place behind a reference, or lends it to code that can, when `is_relevant` accepts the
    /// way to the place, its type and the effect.
    fn changes_behind(
        &self,
        operation: MirOperationId,
        is_relevant: impl Fn(&[MirProjection], TypeId, MirPlaceEffect) -> bool,
    ) -> bool {
        let mut found = false;

        self.premises.operation(operation).kind().for_each_place_effect(
            &mut |storage, projections: &[MirProjection], effect| {
                let changes = matches!(
                    effect,
                    MirPlaceEffect::Initialize
                        | MirPlaceEffect::Assign
                        | MirPlaceEffect::Update
                        | MirPlaceEffect::Borrow(BorrowKind::Mutable)
                );

                let ty = projections
                    .last()
                    .map_or_else(|| self.storage_type(storage), MirProjection::result_type);

                found |= changes && is_behind_reference(projections) && is_relevant(projections, ty, effect);
            },
        );

        found
    }

    /// Returns the types of the values that an operation gives to other code, ends or stores in raw memory.
    fn given_types(&self, operation: MirOperationId) -> impl Iterator<Item = TypeId> {
        let kind = self.premises.operation(operation).kind();
        let mut types = Vec::new();

        if self.hands_operands_over(operation) {
            kind.for_each_operand(|operand| types.push(self.type_of(operand)));
        }

        // The end of a value can run a destructor.
        let ended = kind.ended_type().filter(|_| !self.premises.terms.is_idle(operation));

        types.into_iter().chain(ended)
    }

    /// Whether an operation gives its operands to other code or stores them in raw memory.
    fn hands_operands_over(&self, operation: MirOperationId) -> bool {
        let operation = self.premises.operation(operation);

        match operation.kind() {
            MirOperationKind::Memory(memory) => stores_in_memory(memory),
            _ => ContractCall::of(operation).is_some(),
        }
    }

    fn is_raw(&self, projections: &[MirProjection]) -> bool {
        projections.iter().any(|projection| {
            *projection.kind() == MirProjectionKind::Dereference
                && self.loans().is_raw_pointer(projection.source_type())
        })
    }

    /// Whether the body may have run an operation that `is_relevant` accepts when it gets to a location on the paths that
    /// count.
    fn may_run(&self, location: BodyLocation, is_relevant: impl Fn(MirOperationId) -> bool) -> bool {
        let own = self.premises.facts.block(location);
        let mut before = BTreeSet::new();
        let mut pending = self.premises.facts.predecessors(own).to_vec();

        while let Some(block) = pending.pop() {
            if self.is_reached(block) && before.insert(block) {
                pending.extend(self.premises.facts.predecessors(block));
            }
        }

        let in_own = self
            .premises
            .block(own)
            .operations()
            .iter()
            .take_while(|operation| BodyLocation::Operation(**operation) != location);

        before
            .iter()
            .flat_map(|block| self.premises.block(*block).operations())
            .chain(in_own)
            .any(|operation| is_relevant(*operation))
    }
}

/// Whether an operation on raw memory can store a value there.
const fn stores_in_memory(memory: &MirMemoryOperation) -> bool {
    !matches!(
        memory.kind(),
        Kind::Address { .. }
            | Kind::ByteAddress { .. }
            | Kind::Reinterpret { .. }
            | Kind::Null { .. }
            | Kind::IsNull { .. }
            | Kind::Offset { .. }
            | Kind::Read { .. }
    )
}
