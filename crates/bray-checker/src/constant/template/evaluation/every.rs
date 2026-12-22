use bray_symbols::{ConstantTermId, ConstantValueId, ConstantValueKind, SymbolOrdinal, TypeId};
use num_bigint::BigInt;

use super::evaluator::TemplateEvaluator;
use super::support::TemplateEvaluationFailure;
use crate::CheckerRequestContext;
use crate::constant::{from_big_integer, to_big_integer};

impl<C> TemplateEvaluator<'_, C>
where
    C: CheckerRequestContext + ?Sized,
{
    /// Evaluates whether a condition holds for every integer from the first bound up to, but not including, the second.
    pub(super) fn evaluate_every(
        &mut self,
        (position, position_type): (SymbolOrdinal, TypeId),
        (start, end): (ConstantTermId, ConstantTermId),
        condition: ConstantTermId,
        ty: TypeId,
    ) -> Result<ConstantValueId, TemplateEvaluationFailure> {
        let position_type = self.instantiate_type(position_type)?;
        let mut integer = self.evaluate_bound(start, position_type)?;
        let end = self.evaluate_bound(end, position_type)?;
        let outer = self.positions.get(&position).copied();
        let mut holds = true;

        while holds && integer < end {
            let value = self.intern_value(position_type, ConstantValueKind::Integer(from_big_integer(integer.clone())));

            self.positions.insert(position, value);

            let value = self.evaluate_term(condition, ty)?;

            holds = match self.context.semantic_values().constant_value_data(value).kind() {
                ConstantValueKind::Boolean(value) => *value,
                ConstantValueKind::Error => return Err(TemplateEvaluationFailure::Diagnosed),
                value => panic!("a condition is a Boolean, not {value:?}"),
            };

            integer += 1;
        }

        match outer {
            Some(outer) => self.positions.insert(position, outer),
            None => self.positions.remove(&position),
        };

        Ok(self.intern_value(ty, ConstantValueKind::Boolean(holds)))
    }

    fn evaluate_bound(&mut self, bound: ConstantTermId, ty: TypeId) -> Result<BigInt, TemplateEvaluationFailure> {
        let value = self.evaluate_term(bound, ty)?;

        match self.context.semantic_values().constant_value_data(value).kind() {
            ConstantValueKind::Integer(value) => Ok(to_big_integer(value)),
            ConstantValueKind::Error => Err(TemplateEvaluationFailure::Diagnosed),
            value => panic!("a bound of a range is an integer, not {value:?}"),
        }
    }
}
