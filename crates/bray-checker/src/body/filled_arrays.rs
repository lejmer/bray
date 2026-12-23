//! Whether an array generator fills its array.

use bray_bound_tree::BoundOperator;
use bray_ir::{MirOperand, MirPlace, MirStorageId};
use bray_symbols::{SemanticValueStoreError, TypeData, TypeId};
use num_bigint::BigInt;

use super::dataflow::BodyLocation;
use super::known::{BodyPremises, compare, integer};
use super::terms::RANGE_BOUNDS;
use crate::execution_guarantees::parts::part_of;
use crate::execution_guarantees::{decode_condition, literal_integer, only_type_argument};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// The condition that a source fills an array, and how many elements the source has when that is a known number.
type Filling = (ExecutionCondition, Option<u64>);

impl BodyPremises<'_> {
    /// Returns the condition that `count` elements fill an array.
    pub(super) fn elements_fill_array(
        &self,
        location: BodyLocation,
        count: &MirOperand,
        array: TypeId,
    ) -> Result<Filling, SemanticValueStoreError> {
        let count = self.terms.operand_at(location, count);
        let elements = exact_integer(&count).and_then(|count| count.try_into().ok());

        Ok((compare(BoundOperator::Equal, count, self.array_length(array)?), elements))
    }

    /// Returns the condition that the storage which counts the yields of an iteration holds one.
    pub(super) fn yields_once(&self, location: BodyLocation, yields: MirStorageId) -> ExecutionCondition {
        let ty = self.unit.storage(yields).expect("a storage belongs to its body").ty();

        let yields = self
            .terms
            .operand_at(location, &MirOperand::Copy(MirPlace::new(yields, [], ty)));

        compare(BoundOperator::Equal, yields, integer(ty, BigInt::from(1)))
    }

    /// Returns the condition that a stored range fills an array. It has `end - start` elements when the start isn't
    /// after the end, and none otherwise.
    pub(super) fn range_fills_array(
        &self,
        location: BodyLocation,
        range: MirStorageId,
        array: TypeId,
    ) -> Result<Filling, SemanticValueStoreError> {
        let range_type = self.unit.storage(range).expect("a storage belongs to its body").ty();

        let TypeData::Named { substitution, .. } = self.constants.type_data(range_type) else {
            panic!("an array generator iterates over a range, not {range:?}");
        };

        let bound = only_type_argument(self.constants, *substitution).expect("a range has one type for its bounds");

        let held = self
            .terms
            .operand_at(location, &MirOperand::Copy(MirPlace::new(range, [], range_type)));

        let [start, end] = RANGE_BOUNDS.map(|bound| part_of(&held, bound));

        let exact = exact_integer(&start)
            .zip(exact_integer(&end))
            .and_then(|(start, end)| (end - start).max(BigInt::ZERO).try_into().ok());

        let length = self.array_length(array)?;
        let elements = ExecutionCondition::operation(BoundOperator::Subtract, vec![end.clone(), start.clone()]);

        let all = |conditions| ExecutionCondition::operation(BoundOperator::LogicalAnd, conditions);

        let filled = ExecutionCondition::operation(
            BoundOperator::LogicalOr,
            vec![
                all(vec![
                    compare(BoundOperator::LessEqual, start.clone(), end.clone()),
                    compare(BoundOperator::Equal, elements, length.clone()),
                ]),
                all(vec![
                    compare(BoundOperator::Greater, start, end),
                    compare(BoundOperator::Equal, length, integer(bound, BigInt::ZERO)),
                ]),
            ],
        );

        Ok((filled, exact))
    }

    /// Returns how many elements an array has.
    fn array_length(&self, array: TypeId) -> Result<ExecutionCondition, SemanticValueStoreError> {
        let TypeData::Array { length, .. } = self.constants.type_data(array) else {
            panic!("an array generator makes an array, not {array:?}");
        };

        decode_condition(self.constants, *length, &[])
    }
}

/// Returns the integer that a condition is known to be.
fn exact_integer(condition: &ExecutionCondition) -> Option<BigInt> {
    match condition.kind() {
        ExecutionConditionKind::Literal(value) => literal_integer(value),
        _ => None,
    }
}
