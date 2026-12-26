use std::collections::{BTreeMap, BTreeSet};

use crate::{
    MirBlockId, MirCapacityError, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirStorageKind,
    MirStoreKind, MirTerminator, MirTerminatorKind, MirUnitBuilder, MirValue, MirValueId, MirValueOrigin,
};

impl MirUnitBuilder {
    /// Takes an operation out of a closed block, so that the caller can put other code in its place.
    ///
    /// What follows the operation moves to a new block, which has the result of the operation as its only parameter. The
    /// opened block keeps what comes before the operation, and temporaries keep the values that the new block still reads
    /// from there. The caller continues the opened block and leads it to the new one before finishing the unit.
    ///
    /// Only a checked body runs other code than it was lowered with, so the unit no longer states what to prove about it.
    ///
    /// # Errors
    ///
    /// Returns an error when the new block, a temporary or its store does not fit its identity space.
    pub fn replace_operation(
        &mut self,
        block: MirBlockId,
        operation: MirOperationId,
    ) -> Result<(MirOperation, MirBlockId), MirCapacityError> {
        let removed = self.operation(operation).clone();
        let index = self.block_index(block);
        let opened = &self.blocks[index];
        let terminator = opened.terminator.as_ref().expect("a replaced operation has a closed block");

        let retained = continuation_values(
            &opened.parameters,
            &opened.operations,
            operation,
            terminator.kind(),
            |operation| self.operation(operation),
        );

        let (source, kind) = (opened.source.clone(), opened.kind);

        let next = self.push_block(source, kind)?;
        let position = self.position(index, operation);

        let mut rest = self.blocks[index].operations.split_off(position);
        let mut terminator = self.take_terminator(block);

        rest.remove(0);

        let kept = self.keep_values(block, removed.source(), &retained)?;

        for operation in &rest {
            let operation = &mut self.operations[operation.to_index().expect("operation has a local slot")];
            let mut kind = operation.kind().clone();

            kind.substitute_values(&kept);
            *operation = MirOperation::new(operation.source().clone(), kind, operation.result());
        }

        let mut kind = terminator.kind().clone();

        kind.substitute_values(&kept);
        terminator = MirTerminator::new(terminator.source().clone(), kind);

        let next_index = self.block_index(next);

        if let Some(result) = removed.result() {
            let value = &mut self.values[result.to_index().expect("result has a local slot")];

            *value = MirValue::new(value.source().clone(), value.ty(), MirValueOrigin::BlockParameter(next));

            self.blocks[next_index].parameters.push(result);
        }

        self.blocks[next_index].operations = rest;
        self.blocks[next_index].terminator = Some(terminator);

        if self.entry_checks.remove(&block) {
            self.entry_checks.insert(next);
        }

        self.removed_operations.push(operation);
        self.required_proofs.clear();

        Ok((removed, next))
    }

    /// Stores values at the end of an open block, and returns how later blocks read them.
    fn keep_values(
        &mut self,
        block: MirBlockId,
        source: &crate::MirSourceAnchor,
        values: &BTreeSet<MirValueId>,
    ) -> Result<BTreeMap<MirValueId, MirOperand>, MirCapacityError> {
        let mut kept = BTreeMap::new();

        for value in values {
            let operand = MirOperand::Value(*value);
            let ty = self.operand_type(&operand);
            let place = MirPlace::new(self.push_storage(source.clone(), MirStorageKind::Temporary, ty)?, [], ty);

            self.push_operation(
                block,
                source.clone(),
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: place.clone(),
                    value: operand,
                },
                None,
            )?;

            kept.insert(*value, MirOperand::Copy(place));
        }

        Ok(kept)
    }

    fn operation(&self, operation: MirOperationId) -> &MirOperation {
        &self.operations[operation.to_index().expect("operation has a local slot")]
    }

    fn position(&self, block: usize, operation: MirOperationId) -> usize {
        self.blocks[block]
            .operations
            .iter()
            .position(|candidate| *candidate == operation)
            .expect("a replaced operation belongs to its block")
    }
}

/// Returns the values of a block that exist before one of its operations and that the block still reads after it.
///
/// An expanded block can list newer operations in front of older ones, so only their order in the block tells which
/// values exist.
pub(super) fn continuation_values<'operation>(
    parameters: &[MirValueId],
    operations: &[MirOperationId],
    site: MirOperationId,
    terminator: &MirTerminatorKind,
    operation: impl Fn(MirOperationId) -> &'operation MirOperation,
) -> BTreeSet<MirValueId> {
    let available = parameters
        .iter()
        .copied()
        .chain(
            operations
                .iter()
                .take_while(|candidate| **candidate != site)
                .filter_map(|candidate| operation(*candidate).result()),
        )
        .collect::<BTreeSet<_>>();

    let mut values = BTreeSet::new();

    let mut visit = |operand: &MirOperand| {
        if let MirOperand::Value(value) = operand
            && available.contains(value)
        {
            values.insert(*value);
        }
    };

    for candidate in operations.iter().skip_while(|candidate| **candidate != site).skip(1) {
        operation(*candidate).kind().for_each_operand(&mut visit);
    }

    terminator.for_each_input(&mut visit);

    terminator.for_each_edge(|edge| {
        for argument in edge.arguments() {
            argument.for_each_operand(&mut visit);
        }
    });

    values
}

#[cfg(test)]
mod tests {
    use bray_mir_construction::MirConstructionCapability;
    use bray_testing::test_bound_unit;

    use crate::{
        MirBlockKind, MirEdge, MirImmediateValue, MirOperand, MirOperationKind, MirSourceAnchor, MirStoreKind,
        MirTerminatorKind, MirUnaryOperator, MirUnitBuilder, MirUnitKind, MirValueOrigin,
    };

    #[test]
    fn a_replaced_operation_hands_its_result_and_earlier_values_to_a_new_block() {
        let bound = test_bound_unit(802);
        let source = MirSourceAnchor::from(bound.key().source());
        let ty = crate::test_support::test_type();

        let mut builder = MirUnitBuilder::for_bound(
            MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            crate::test_support::test_target(),
        );

        let entry = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let literal = |value| MirOperand::Immediate { ty, value: MirImmediateValue::Boolean(value) };

        let mut negate = |operand| {
            builder
                .push_operation(
                    entry,
                    source.clone(),
                    MirOperationKind::Unary { operator: MirUnaryOperator::Not, operand },
                    Some(ty),
                )
                .expect("fixture operation must fit its identity space")
        };

        let earlier = negate(literal(false)).result().expect("fixture operation has a result");
        let site = negate(literal(true));
        let replaced = site.result().expect("fixture operation has a result");

        negate(MirOperand::Value(earlier));

        builder.set_terminator(
            entry,
            source.clone(),
            MirTerminatorKind::Return { value: Some(MirOperand::Value(replaced)) },
        );

        let unit = builder.finish(entry);

        assert_eq!(unit.validate(), Ok(()));

        let mut builder = MirUnitBuilder::for_expansion(MirConstructionCapability::obtain(), &unit);

        let (removed, next) = builder
            .replace_operation(entry, site.operation())
            .expect("fixture replacement must fit its identity spaces");

        assert_eq!(removed.result(), Some(replaced));

        builder.set_terminator(entry, source, MirTerminatorKind::Goto(MirEdge::new(next, [literal(false)])));

        let unit = builder.finish(entry);

        assert_eq!(unit.validate(), Ok(()));

        // The value from before the operation, and the store that keeps it.
        let [_, store] = unit.block(entry).expect("the opened block remains").operations() else {
            panic!("only the kept value remains in front of the operation: {unit:#?}");
        };

        let MirOperationKind::Store { kind: MirStoreKind::Initialize, destination, value } =
            unit.operation(*store).expect("the store remains").kind()
        else {
            panic!("a temporary keeps the earlier value: {unit:#?}");
        };

        assert_eq!(*value, MirOperand::Value(earlier));

        let block = unit.block(next).expect("a new block follows");

        let ([parameter], [later]) = (block.parameters(), block.operations()) else {
            panic!("the new block takes the result and the later operation: {unit:#?}");
        };

        assert_eq!(
            unit.value(*parameter).map(crate::MirValue::origin),
            Some(MirValueOrigin::BlockParameter(next))
        );

        assert!(matches!(
            unit.operation(*later).expect("the later operation remains").kind(),
            MirOperationKind::Unary { operand: MirOperand::Copy(place), .. } if place == destination
        ));

        assert!(matches!(
            block.terminator().kind(),
            MirTerminatorKind::Return { value: Some(MirOperand::Value(value)) } if value == parameter
        ));
    }
}
