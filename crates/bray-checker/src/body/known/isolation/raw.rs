use std::collections::BTreeSet;

use bray_bound_tree::CheckedMemoryOperationKind as Kind;
use bray_ir::{MirMemoryOperation, MirOperation, MirOperationKind, MirPlaceEffect, MirProjection, MirProjectionKind};
use bray_symbols::BorrowKind;

use super::storage::Isolations;
use crate::body::dataflow::BodyLocation;
use crate::body::known::operations::ContractCall;
use crate::body::loans::is_behind_reference;

impl Isolations<'_, '_> {
    /// Whether the body may have stored a borrow in memory that a raw pointer addresses when it gets to a location, itself
    /// or through a call.
    pub(super) fn stores_raw_borrows(&self, location: BodyLocation) -> bool {
        let rules = &self.loans().rules;

        self.operations_before(location).into_iter().any(|operation| {
            let kind = operation.kind();
            let mut stores = false;

            kind.for_each_place_effect(&mut |storage, projections: &[MirProjection], effect| {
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

                stores |= changes
                    && is_behind_reference(projections)
                    && self.is_raw(projections)
                    && self.loans().carries_borrows(ty);
            });

            let hands_over = match kind {
                MirOperationKind::Memory(memory) => stores_in_memory(memory),
                _ => ContractCall::of(operation).is_some(),
            };

            if hands_over {
                kind.for_each_operand(|operand| stores |= (rules.leads_to_raw_borrows)(self.type_of(operand)));
            }

            stores
        })
    }

    fn is_raw(&self, projections: &[MirProjection]) -> bool {
        projections.iter().any(|projection| {
            *projection.kind() == MirProjectionKind::Dereference
                && self.loans().is_raw_pointer(projection.source_type())
        })
    }

    /// Returns the operations that the body may have run when it gets to a location.
    fn operations_before(&self, location: BodyLocation) -> Vec<&MirOperation> {
        let own = self.premises.facts.block(location);
        let mut before = BTreeSet::new();
        let mut pending = self.premises.facts.predecessors(own).to_vec();

        while let Some(block) = pending.pop() {
            if before.insert(block) {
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
            .map(|operation| self.premises.operation(*operation))
            .collect()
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
