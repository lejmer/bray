use bray_ir::{MirOperationId, MirOperationKind, MirPlace, MirUnit};

use super::dataflow::BodyLocation;
use super::facts::BodyFacts;
use super::terms::BodyTerms;

/// Returns whether a body moves a value out of raw storage, or stores one there.
pub fn has_raw_accesses(unit: &MirUnit) -> bool {
    unit.operations().iter().any(
        |operation| matches!(operation.kind(), MirOperationKind::Memory(memory) if memory.pointee_effect().is_some()),
    )
}

/// Returns the places of the body's own storage that its raw reads and writes reach, so the analyses see those accesses
/// as a move out of the place and a store into it.
///
/// A raw read of a value without a copy contract moves it out of its storage, so the owner of that storage must not end
/// the value again. The body knows the place when the pointer is the address of a borrow of it. Storage that any other
/// pointer reaches isn't a place of the body, so the code around the access answers for what it holds.
pub fn raw_accesses(unit: &MirUnit, facts: &BodyFacts, terms: &BodyTerms<'_>) -> Vec<(MirOperationId, MirPlace)> {
    let mut accesses = Vec::new();

    for block in facts.order() {
        let block = unit.block(*block).unwrap_or_else(|| panic!("{block:?} belongs to its body"));

        for id in block.operations() {
            let operation = unit.operation(*id).unwrap_or_else(|| panic!("{id:?} belongs to its body"));

            let MirOperationKind::Memory(memory) = operation.kind() else {
                continue;
            };

            if memory.pointee_effect().is_none() {
                continue;
            }

            if let Some(path) = terms.addressed_at(BodyLocation::Operation(*id), &memory.operands()[0]) {
                accesses.push((*id, facts.move_paths().place(unit.unit(), path)));
            }
        }
    }

    accesses
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{CheckedMemoryOperationKind, MemoryAddressKind, MemoryReadKind};
    use bray_ir::{
        MirBlockId, MirMemoryOperation, MirOperand, MirOperationKind, MirPlace, MirStorageKind, MirUnit, MirValueId,
    };
    use bray_symbols::BorrowKind;

    use super::{has_raw_accesses, raw_accesses};
    use crate::body::facts::BodyFacts;
    use crate::body::loans::BodyLoans;
    use crate::body::terms::BodyTerms;
    use crate::body::test_support::{Body, NO_CONDITIONS, RETURN, branch, goto, rules};

    fn memory(
        body: &mut Body,
        block: MirBlockId,
        kind: CheckedMemoryOperationKind,
        operands: &[(MirOperand, bray_symbols::TypeId)],
        result: bool,
    ) -> Option<MirValueId> {
        let result = result.then_some(body.ty);

        let operation = MirMemoryOperation::new(
            kind,
            operands.iter().map(|(operand, _)| operand.clone()),
            operands.iter().map(|(_, ty)| *ty),
            result,
        );

        body.builder
            .push_operation(
                block,
                body.source.clone(),
                MirOperationKind::Memory(Box::new(operation)),
                result,
            )
            .expect("test operation fits")
            .result()
    }

    /// Makes a raw pointer to a place.
    fn address(body: &mut Body, block: MirBlockId, place: &MirPlace) -> MirOperand {
        let borrow = body.borrow(block, BorrowKind::Mutable, place);
        let kind = CheckedMemoryOperationKind::Address { kind: MemoryAddressKind::Mutable, pointee: body.ty };
        let pointer = memory(body, block, kind, &[(MirOperand::Value(borrow), body.ty)], true);

        MirOperand::Value(pointer.expect("an address has a result"))
    }

    fn read(body: &mut Body, block: MirBlockId, pointer: MirOperand, kind: MemoryReadKind) {
        let kind = CheckedMemoryOperationKind::Read { pointee: body.ty, kind };

        memory(body, block, kind, &[(pointer, body.ty)], true);
    }

    fn accessed(body: Body, entry: MirBlockId) -> (MirUnit, Vec<MirPlace>) {
        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let places = raw_accesses(&unit, &facts, &terms)
            .into_iter()
            .map(|(_, place)| place)
            .collect();

        (unit, places)
    }

    #[test]
    fn a_raw_move_and_a_raw_write_reach_the_part_that_their_pointer_addresses() {
        let mut body = Body::new();
        let owner = body.storage(MirStorageKind::Parameter(0));
        let pointer = body.storage(MirStorageKind::Local);
        let entry = body.block();
        let part = body.part(&owner, 1);

        let address = address(&mut body, entry, &part);

        // The pointer keeps naming the part after the body stores it.
        body.store(entry, &pointer, address);
        read(&mut body, entry, MirOperand::Copy(pointer.clone()), MemoryReadKind::Move);

        let zero = body.constant(0);
        let write = CheckedMemoryOperationKind::Write { pointee: body.ty };
        let ty = body.ty;

        memory(&mut body, entry, write, &[(MirOperand::Copy(pointer), ty), (zero, ty)], false);

        body.end(entry, RETURN);

        let (_, places) = accessed(body, entry);

        assert_eq!(places, [part.clone(), part]);
    }

    #[test]
    fn a_raw_copy_leaves_its_source_as_it_is() {
        let mut body = Body::new();
        let owner = body.storage(MirStorageKind::Parameter(0));
        let entry = body.block();

        let address = address(&mut body, entry, &owner);

        read(&mut body, entry, address, MemoryReadKind::Copy);
        body.end(entry, RETURN);

        let (unit, places) = accessed(body, entry);

        assert!(!has_raw_accesses(&unit));
        assert_eq!(places, []);
    }

    #[test]
    fn a_pointer_that_may_address_two_places_names_neither() {
        let mut body = Body::new();

        let [condition, first, second] = [0, 1, 2].map(|input| body.storage(MirStorageKind::Parameter(input)));

        let pointer = body.storage(MirStorageKind::Local);

        let [entry, then, otherwise, join] = [body.block(), body.block(), body.block(), body.block()];

        body.end(
            entry,
            branch(
                &condition,
                bray_ir::MirEdge::new(then, []),
                bray_ir::MirEdge::new(otherwise, []),
            ),
        );

        for (block, place) in [(then, first), (otherwise, second)] {
            let address = address(&mut body, block, &place);

            body.store(block, &pointer, address);
            body.end(block, goto(join));
        }

        read(&mut body, join, MirOperand::Copy(pointer), MemoryReadKind::Move);
        body.end(join, RETURN);

        let (unit, places) = accessed(body, entry);

        assert!(has_raw_accesses(&unit));
        assert_eq!(places, []);
    }
}
