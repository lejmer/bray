//! Whether an array generator fills its array.

use bray_bound_tree::BoundOperator;
use bray_ir::{MirOperand, MirPlace, MirStorageId};
use bray_symbols::{SemanticValueStoreError, TypeData, TypeId};
use num_bigint::BigInt;

use super::dataflow::BodyLocation;
use super::known::{BodyPremises, compare, integer};
use super::recursion::RemainingFunction;
use super::terms::RANGE_BOUNDS;
use crate::execution_guarantees::parts::part_of;
use crate::execution_guarantees::{decode_condition, literal_integer, only_type_argument};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// How proofs count the elements of a source, by its cursor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceCount {
    /// The cursor is a range, whose bounds say it. A range can have more elements than `usize` can count.
    Range,
    /// The cursor's `remaining` function returns it.
    Remaining(RemainingFunction),
}

/// What is known about how many elements a source has that doesn't fill its array.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceElements {
    /// Its cursor doesn't always know how many elements are left.
    Uncounted,
    /// The cursor knows the number, but not enough is known about it.
    Unproven,
    /// Exactly this many.
    Exact(u64),
}

/// The condition that a source fills an array, and what is known when it doesn't.
type Filling = (ExecutionCondition, SourceElements);

impl BodyPremises<'_> {
    /// Returns the condition that the source of a cursor fills an array.
    pub(super) fn source_fills_array(
        &self,
        location: BodyLocation,
        cursor: MirStorageId,
        (source, array): (TypeId, TypeId),
    ) -> Result<Filling, SemanticValueStoreError> {
        let ty = self.unit.storage(cursor).expect("a storage belongs to its body").ty();

        let held = self
            .terms
            .operand_at(location, &MirOperand::Copy(MirPlace::new(cursor, [], ty)));

        let remaining = match self.source_counts.get(&ty) {
            Some(SourceCount::Range) => return self.range_fills_array(&held, ty, array),
            Some(SourceCount::Remaining(remaining)) => remaining,
            None => return Ok((ExecutionCondition::boolean(false), SourceElements::Uncounted)),
        };

        let filled = match self.remaining_of(remaining, [&held]) {
            Some([remaining]) => ExecutionCondition::operation(
                BoundOperator::LogicalAnd,
                vec![
                    remaining.is_known,
                    compare(BoundOperator::Equal, remaining.count, self.array_length(array)?),
                ],
            ),
            None => ExecutionCondition::boolean(false),
        };

        // An array says how many elements it has with its type.
        let elements = match self.constants.type_data(self.constants.unborrowed_type(source)) {
            TypeData::Array { .. } => exact_integer(&self.array_length(self.constants.unborrowed_type(source))?),
            _ => None,
        };

        Ok((filled, exact_elements(elements)))
    }

    /// Returns the condition that the storage which counts the yields of an iteration holds one.
    pub(super) fn yields_once(&self, location: BodyLocation, yields: MirStorageId) -> ExecutionCondition {
        let ty = self.unit.storage(yields).expect("a storage belongs to its body").ty();

        let yields = self
            .terms
            .operand_at(location, &MirOperand::Copy(MirPlace::new(yields, [], ty)));

        compare(BoundOperator::Equal, yields, integer(ty, BigInt::from(1)))
    }

    /// Returns the condition that a range fills an array. It has `end - start` elements when the start isn't after the
    /// end, and none otherwise.
    fn range_fills_array(
        &self,
        range: &ExecutionCondition,
        range_type: TypeId,
        array: TypeId,
    ) -> Result<Filling, SemanticValueStoreError> {
        let TypeData::Named { substitution, .. } = self.constants.type_data(range_type) else {
            panic!("an array generator iterates over a range, not {range_type:?}");
        };

        let bound = only_type_argument(self.constants, *substitution).expect("a range has one type for its bounds");

        let [start, end] = RANGE_BOUNDS.map(|bound| part_of(range, bound));

        let exact = exact_integer(&start)
            .zip(exact_integer(&end))
            .map(|(start, end)| (end - start).max(BigInt::ZERO));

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

        Ok((filled, exact_elements(exact)))
    }

    /// Returns how many elements an array has.
    fn array_length(&self, array: TypeId) -> Result<ExecutionCondition, SemanticValueStoreError> {
        let TypeData::Array { length, .. } = self.constants.type_data(array) else {
            panic!("an array generator makes an array, not {array:?}");
        };

        decode_condition(self.constants, *length, &[])
    }
}

/// Returns what a number of elements that may be known says about a source.
fn exact_elements(elements: Option<BigInt>) -> SourceElements {
    elements
        .and_then(|elements| elements.try_into().ok())
        .map_or(SourceElements::Unproven, SourceElements::Exact)
}

/// Returns the integer that a condition is known to be.
fn exact_integer(condition: &ExecutionCondition) -> Option<BigInt> {
    match condition.kind() {
        ExecutionConditionKind::Literal(value) => literal_integer(value),
        _ => None,
    }
}
