use bray_ir::{MirBinaryOperator, MirBlockId, MirBlockKind, MirEdge, MirOperand, MirTerminatorKind};
use bray_symbols::{ConstantTermId, SymbolOrdinal, TypeId};

use super::core::{PredicateLowerer, PredicateLoweringContext, capacity};

impl<C: PredicateLoweringContext + ?Sized> PredicateLowerer<'_, C> {
    /// Tests a condition for every integer from the first bound up to, but not including, the second, until it fails.
    pub(super) fn every(
        &mut self,
        block: MirBlockId,
        (position, ty): (SymbolOrdinal, TypeId),
        (start, end): (ConstantTermId, ConstantTermId),
        condition: ConstantTermId,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        let ty = self.context.predicate_type(ty)?;

        let (block, start) = self.term(block, start, ty)?;

        let (block, end) = self.term(block, end, ty)?;

        let start = self.convert(block, start, ty)?;
        let end = self.convert(block, end, ty)?;

        let header = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let integer = self.parameter(header, ty)?;

        self.terminate(block, MirTerminatorKind::Goto(MirEdge::new(header, [start])))?;

        let remains = self.machine(
            header,
            MirBinaryOperator::LessThan,
            MirOperand::Value(integer),
            end,
            self.boolean,
        )?;

        let (body, completed) = self.branch_blocks(header, remains)?;

        let outer = self.positions.insert(position, integer);

        let (body, holds) = self.term(body, condition, self.boolean)?;

        match outer {
            Some(outer) => self.positions.insert(position, outer),
            None => self.positions.remove(&position),
        };

        let (held, failed) = self.branch_blocks(body, holds)?;

        let one = self.integer(ty, 1)?;
        let next = self.machine(held, MirBinaryOperator::Add, MirOperand::Value(integer), one, ty)?;

        self.terminate(held, MirTerminatorKind::Goto(MirEdge::new(header, [next])))?;

        let join = self
            .builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(capacity)?;

        let result = self.parameter(join, self.boolean)?;

        for (block, value) in [(completed, true), (failed, false)] {
            let value = self.boolean_value(value);

            self.terminate(block, MirTerminatorKind::Goto(MirEdge::new(join, [value])))?;
        }

        Ok((join, MirOperand::Value(result)))
    }
}
