use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{
    MirBlock, MirBlockId, MirOperand, MirOperationKind, MirStorage, MirStorageId, MirStorageKind, MirStoreKind,
    MirTerminatorKind, MirUnit, MirValueId,
};

/// Counts how often the operations and terminators of a unit use each value.
pub(super) fn value_uses(unit: &MirUnit) -> BTreeMap<MirValueId, usize> {
    let mut uses = BTreeMap::new();

    let mut count = |operand: &MirOperand| {
        if let MirOperand::Value(value) = operand {
            *uses.entry(*value).or_default() += 1;
        }
    };

    for block in unit.blocks() {
        for operation in block.operations() {
            unit.operation(*operation)
                .expect("MIR block retains its operations")
                .kind()
                .for_each_operand(&mut count);
        }

        let terminator = block.terminator().kind();

        terminator.for_each_input(&mut count);

        terminator.for_each_edge(|edge| {
            for argument in edge.arguments() {
                argument.for_each_operand(&mut count);
            }
        });
    }

    uses
}

/// The parts of a unit that only hold its result, so that they can rest in the storage that the caller provides.
///
/// A returned value leaves its block with the terminator, and a block has at most one of them. A returned storage is
/// filled and returned in one block, with the returned value of that block. Two of them therefore never need the
/// storage for different results. The caller does not read the storage when the unit fails.
#[derive(Default)]
pub(in crate::translation::unit) struct ReturnedResults {
    values: BTreeSet<MirValueId>,
    storages: BTreeSet<MirStorageId>,
}

impl ReturnedResults {
    pub(in crate::translation::unit) fn contains_value(&self, value: MirValueId) -> bool {
        self.values.contains(&value)
    }

    pub(in crate::translation::unit) fn contains_storage(&self, storage: MirStorageId) -> bool {
        self.storages.contains(&storage)
    }
}

/// Finds the block parameters, call results and storages that a unit only returns.
pub(in crate::translation::unit) fn returned_results(unit: &MirUnit) -> ReturnedResults {
    let uses = value_uses(unit);
    let references = storage_references(unit);
    let mut filled = BTreeMap::<MirStorageId, usize>::new();

    for (_, block, result) in returns(unit) {
        for storage in stored_result(unit, block, result, |_| true).1 {
            *filled.entry(storage).or_default() += 1;
        }
    }

    // Every block that returns the storage also fills it, so nothing else refers to it.
    let only_returned =
        |storage: MirStorageId| filled.get(&storage).map(|blocks| blocks * 2) == references.get(&storage).copied();

    let mut returned = ReturnedResults::default();
    let mut results = BTreeMap::new();

    for (id, block, result) in returns(unit) {
        let (result, storages) = stored_result(unit, block, result, only_returned);

        returned.storages.extend(storages);
        results.insert(id, result);
    }

    let mut blocks = BTreeSet::new();

    // Edges carry a value to a parameter that is known to be returned, so the search starts at the returns.
    loop {
        let before = blocks.len();

        for (id, block) in unit.blocks_with_ids() {
            if blocks.contains(&id) {
                continue;
            }

            let value = candidates(unit, block).find(|value| {
                let returning = match results.get(&id) {
                    Some(result) => usize::from(**result == MirOperand::Value(*value)),
                    None => carrying_uses(unit, block, *value, &returned),
                };

                returning > 0 && uses.get(value) == Some(&returning)
            });

            if let Some(value) = value {
                returned.values.insert(value);
                blocks.insert(id);
            }
        }

        if blocks.len() == before {
            return returned;
        }
    }
}

fn returns(unit: &MirUnit) -> impl Iterator<Item = (MirBlockId, &MirBlock, &MirOperand)> {
    unit.blocks_with_ids()
        .filter_map(|(id, block)| match block.terminator().kind() {
            MirTerminatorKind::Return { value: Some(result) } => Some((id, block, result)),
            _ => None,
        })
}

fn storage_references(unit: &MirUnit) -> BTreeMap<MirStorageId, usize> {
    let mut references = BTreeMap::new();

    let mut count = |storage| *references.entry(storage).or_default() += 1;

    for block in unit.blocks() {
        for operation in block.operations() {
            bray_ir::for_each_operation_storage(
                unit.operation(*operation).expect("MIR block retains its operations").kind(),
                &mut count,
            );
        }

        bray_ir::for_each_terminator_storage(block.terminator().kind(), &mut count);
    }

    // A pointer that names a storage reaches it without a reference to it.
    unit.storages()
        .iter()
        .filter_map(MirStorage::addresses)
        .for_each(|place| count(place.storage()));

    references
}

/// Follows the result of a returning block back through the storages that the block only passes it along in.
fn stored_result<'unit>(
    unit: &'unit MirUnit,
    block: &'unit MirBlock,
    mut result: &'unit MirOperand,
    only_returned: impl Fn(MirStorageId) -> bool,
) -> (&'unit MirOperand, Vec<MirStorageId>) {
    let mut storages = Vec::new();

    for operation in block.operations().iter().rev() {
        let MirOperand::Move(place) = result else {
            break;
        };

        let storage = place.storage();

        let passes_along = place.projections().is_empty()
            && only_returned(storage)
            && unit.storage(storage).is_some_and(|storage| {
                matches!(
                    storage.kind(),
                    MirStorageKind::Local | MirStorageKind::Temporary | MirStorageKind::Return
                )
            });

        if !passes_along {
            break;
        }

        if let MirOperationKind::Store { kind: MirStoreKind::Initialize, destination, value } =
            unit.operation(*operation).expect("MIR block retains its operations").kind()
            && destination == place
        {
            storages.push(storage);
            result = value;
        }
    }

    (result, storages)
}

/// Returns the values of a block whose storage the unit can choose.
fn candidates<'unit>(unit: &'unit MirUnit, block: &'unit MirBlock) -> impl Iterator<Item = MirValueId> + 'unit {
    let results = block.operations().iter().filter_map(|operation| {
        let operation = unit.operation(*operation).expect("MIR block retains its operations");

        matches!(operation.kind(), MirOperationKind::Call(_))
            .then(|| operation.result())
            .flatten()
    });

    block.parameters().iter().copied().chain(results)
}

/// Counts the edge arguments of a block that carry a value to a returned parameter.
fn carrying_uses(unit: &MirUnit, block: &MirBlock, value: MirValueId, returned: &ReturnedResults) -> usize {
    let operand = MirOperand::Value(value);
    let mut count = 0;

    block.terminator().kind().for_each_edge(|edge| {
        let target = unit.block(edge.target()).expect("a MIR edge enters a block of its unit");

        count += target
            .parameters()
            .iter()
            .zip(edge.arguments())
            .filter(|(parameter, argument)| *argument == &operand && returned.contains_value(**parameter))
            .count();
    });

    count
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundCallResult;
    use bray_ir::{
        MirBlockId, MirBlockKind, MirCall, MirCallTarget, MirEdge, MirOperand, MirOperationKind, MirPlace,
        MirRuntimeReference, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirValueId,
    };
    use bray_runtime_interface::RuntimeAbiRole;

    use super::super::fixture::{Fixture, fixture};
    use super::returned_results;

    impl Fixture {
        fn block(&mut self) -> MirBlockId {
            self.builder
                .push_block(self.source.clone(), MirBlockKind::Ordinary)
                .expect("fixture block must fit its identity space")
        }

        fn local(&mut self) -> MirPlace {
            let ty = self.report.ty();

            let storage = self
                .builder
                .push_storage(self.source.clone(), MirStorageKind::Local, ty)
                .expect("fixture storage must fit its identity space");

            MirPlace::new(storage, [], ty)
        }

        fn parameter(&mut self, block: MirBlockId) -> MirValueId {
            self.builder
                .push_block_parameter(block, self.source.clone(), self.report.ty())
                .expect("fixture parameter must fit its identity space")
        }

        fn call(&mut self, block: MirBlockId) -> MirValueId {
            let ty = self.report.ty();
            let abi = self.builder.target().runtime_abi();

            let call = MirCall::protocol(
                MirCallTarget::Runtime(MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, abi)),
                BoundCallResult::Immediate(ty),
                [],
                [],
            );

            self.builder
                .push_operation(block, self.source.clone(), MirOperationKind::Call(Box::new(call)), Some(ty))
                .expect("fixture operation must fit its identity space")
                .result()
                .expect("the fixture call has a result")
        }

        fn store(&mut self, block: MirBlockId, destination: &MirPlace, value: MirOperand) {
            self.builder
                .push_operation(
                    block,
                    self.source.clone(),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: destination.clone(),
                        value,
                    },
                    None,
                )
                .expect("fixture operation must fit its identity space");
        }

        fn end(&mut self, block: MirBlockId, terminator: MirTerminatorKind) {
            self.builder.set_terminator(block, self.source.clone(), terminator);
        }

        fn returning(&mut self, block: MirBlockId, value: MirOperand) {
            self.end(block, MirTerminatorKind::Return { value: Some(value) });
        }

        fn finish(self) -> MirUnit {
            self.builder.finish(self.entry)
        }
    }

    #[test]
    fn a_result_rests_in_the_caller_storage_from_its_call_to_the_return() {
        let mut fixture = fixture();

        let [first, second, join] = std::array::from_fn(|_| fixture.block());

        let results = [first, second].map(|block| fixture.call(block));
        let joined = fixture.parameter(join);
        let local = fixture.local();

        for (block, result) in [first, second].into_iter().zip(results) {
            fixture.end(block, MirTerminatorKind::Goto(MirEdge::new(join, [MirOperand::Value(result)])));
        }

        fixture.store(join, &local, MirOperand::Value(joined));
        fixture.returning(join, MirOperand::Move(local.clone()));

        let returned = returned_results(&fixture.finish());

        assert!(results.into_iter().all(|result| returned.contains_value(result)));
        assert!(returned.contains_value(joined));
        assert!(returned.contains_storage(local.storage()));
    }

    #[test]
    fn a_result_with_another_use_keeps_its_own_storage() {
        let mut fixture = fixture();

        let [block, join] = std::array::from_fn(|_| fixture.block());

        let result = fixture.call(block);
        let joined = fixture.parameter(join);
        let other = fixture.local();

        fixture.store(block, &other, MirOperand::Value(result));

        fixture.end(block, MirTerminatorKind::Goto(MirEdge::new(join, [MirOperand::Value(result)])));

        fixture.returning(join, MirOperand::Value(joined));

        let returned = returned_results(&fixture.finish());

        assert!(!returned.contains_value(result));
        assert!(returned.contains_value(joined));
    }

    #[test]
    fn returns_can_share_the_storage_that_each_of_them_fills() {
        let mut fixture = fixture();
        let blocks: [_; 2] = std::array::from_fn(|_| fixture.block());
        let shared = fixture.local();

        let results = blocks.map(|block| {
            let result = fixture.call(block);

            fixture.store(block, &shared, MirOperand::Value(result));
            fixture.returning(block, MirOperand::Move(shared.clone()));

            result
        });

        let returned = returned_results(&fixture.finish());

        assert!(returned.contains_storage(shared.storage()));
        assert!(results.into_iter().all(|result| returned.contains_value(result)));
    }

    #[test]
    fn a_storage_that_another_block_reads_stays_local() {
        let mut fixture = fixture();

        let [block, reader] = std::array::from_fn(|_| fixture.block());

        let result = fixture.call(block);

        let [local, other] = std::array::from_fn(|_| fixture.local());

        fixture.store(block, &local, MirOperand::Value(result));
        fixture.returning(block, MirOperand::Move(local.clone()));

        fixture.store(reader, &other, MirOperand::Copy(local.clone()));
        fixture.end(reader, MirTerminatorKind::Unreachable);

        let returned = returned_results(&fixture.finish());

        assert!(!returned.contains_storage(local.storage()));
        assert!(!returned.contains_value(result));
    }
}
