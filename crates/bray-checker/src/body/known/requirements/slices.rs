use bray_bound_tree::{BoundOperator, StorageProjection};
use bray_ir::{MirOperationKind, MirPlace, MirProjectionKind, MirValueOrigin};
use num_bigint::BigInt;

use super::super::find::BodyPremises;
use super::super::paths::not;
use super::super::promises::{compare, integer};
use super::implied::or;
use crate::body::dataflow::BodyLocation;
use crate::body::terms::{BodyTerms, BodyValueName, TermsAt};
use crate::execution_guarantees::{ExecutionCallee, array_length};
use crate::{ExecutionCondition, ExecutionConditionKind};

impl BodyPremises<'_> {
    /// Returns the elements that a borrow of a range of a slice or an array reaches, as elements of the whole sequence.
    /// `terms` name the sequence and `values` its bounds.
    pub(in crate::body::known) fn slice_of(
        &self,
        place: &MirPlace,
        terms: &TermsAt<'_>,
        values: &TermsAt<'_>,
    ) -> Option<ExecutionCondition> {
        let (range, whole) = place.projections().split_last()?;

        let MirProjectionKind::Slice { start, end } = range.kind() else {
            return None;
        };

        let whole = MirPlace::new(place.storage(), whole.iter().cloned(), range.source_type());
        let bound = |bound: &Option<_>| bound.as_ref().map(|bound| values.operand(bound));
        let slice = terms.place(&whole).slice(bound(start), bound(end));

        (!slice.is_unknown()).then_some(slice)
    }

    /// Returns what holds for the length of a slice, for an element of one or for a condition about its elements, or `None`
    /// when a value is none of them.
    pub(super) fn known_of_slice(&self, value: &ExecutionCondition) -> Option<Vec<ExecutionCondition>> {
        let known = match value.kind() {
            ExecutionConditionKind::Call(ExecutionCallee::Function(function), _, _, operands, _) => {
                self.length.filter(|(length, _)| length == function)?;

                let [sequence] = &operands[..] else {
                    return None;
                };

                self.slice_length(value, sequence)?
            }
            ExecutionConditionKind::Element(sequence, index) => {
                let whole = self.sliced(sequence, self.terms)?.element(index.as_ref().clone());

                ExecutionCondition::value_alias(value.clone(), whole)
            }
            ExecutionConditionKind::Projection(StorageProjection::ElementFromStart(position), sequence) => {
                let (_, returned) = self.length?;

                let index = integer(returned.ty, BigInt::from(position.raw()));

                ExecutionCondition::value_alias(value.clone(), self.sliced(sequence, self.terms)?.element(index))
            }
            ExecutionConditionKind::Every { .. } => {
                let whole = value.with_sequences(&|sequence, _| self.sliced(sequence, self.terms));

                if whole == *value {
                    return None;
                }

                compare(BoundOperator::Equal, value.clone(), whole)
            }
            _ => return None,
        };

        (!known.contains_unknown()).then(|| vec![known])
    }

    /// Returns that the length of a slice is the distance of its bounds. Without evidence that the bounds lie in the
    /// sequence in order, no such slice exists, and its length says nothing.
    fn slice_length(&self, length: &ExecutionCondition, sequence: &ExecutionCondition) -> Option<ExecutionCondition> {
        let mut sequence = sequence.computed_value();

        while let ExecutionConditionKind::Descriptor(_, value) = sequence.kind() {
            sequence = value.computed_value();
        }

        let (_, returned) = self.length?;

        let type_of = |sequence: &_| Some(self.constants.unborrowed_type(self.groups.types().type_of(sequence)?));

        // The slice of a whole array is that array.
        let ExecutionConditionKind::Slice { sequence, start, end } = sequence.kind() else {
            return array_length(self.constants, type_of(sequence)?, returned.ty)
                .map(|whole| ExecutionCondition::value_alias(length.clone(), whole));
        };

        let ty = type_of(sequence)?;
        let whole = self.length(sequence, ty)?;

        let start = start.as_deref().cloned().unwrap_or_else(|| integer(returned.ty, BigInt::ZERO));

        let end = end.as_deref().cloned().unwrap_or_else(|| whole.clone());

        let exists = [
            compare(BoundOperator::GreaterEqual, start.clone(), integer(returned.ty, BigInt::ZERO)),
            compare(BoundOperator::LessEqual, start.clone(), end.clone()),
            compare(BoundOperator::LessEqual, end.clone(), whole),
        ];

        let distance = ExecutionCondition::operation(BoundOperator::Subtract, vec![end, start]);

        Some(or(
            exists.into_iter().map(not).collect(),
            ExecutionCondition::value_alias(length.clone(), distance),
        ))
    }

    /// Returns a slice by its bounds in the whole sequence, which `terms` name, when a value is one.
    pub(in crate::body::known) fn sliced(
        &self,
        value: &ExecutionCondition,
        terms: &BodyTerms<'_>,
    ) -> Option<ExecutionCondition> {
        match value.kind() {
            ExecutionConditionKind::Slice { .. } => Some(value.clone()),
            ExecutionConditionKind::BodyValue(BodyValueName::Value(id), _) => {
                let origin = self.unit.value(*id).expect("a named value belongs to its body").origin();

                let MirValueOrigin::Operation(operation) = origin else {
                    return None;
                };

                let MirOperationKind::Borrow { place, .. } = self.operation(operation).kind() else {
                    return None;
                };

                let location = BodyLocation::Operation(operation);

                terms.at(location, |terms| {
                    self.terms.at(location, |values| self.slice_of(place, terms, values))
                })
            }
            _ => None,
        }
    }

    /// Whether the body borrows a range of a slice or an array.
    pub(super) fn borrows_slices(&self) -> bool {
        *self.implied.borrows_slices.get_or_init(|| {
            self.unit.operations().iter().any(|operation| {
                matches!(operation.kind(), MirOperationKind::Borrow { place, .. }
                    if place.projections().last().is_some_and(|last| matches!(last.kind(), MirProjectionKind::Slice { .. })))
            })
        })
    }
}
