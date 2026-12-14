use std::sync::Arc;

use bray_bound_tree::{ConstructionInputId, ConstructionTarget, StorageProjection};
use bray_ir::{MirAggregate, MirAggregateKind, MirConstruction, MirOperand, MirValueId};
use bray_symbols::{SymbolOrdinal, TypeData};

use super::analysis::{TermAnalysis, TermState};
use super::names::BodyValueName;
use crate::{ExecutionCondition, ExecutionConditionKind};

impl TermAnalysis<'_> {
    /// Returns the term of a nullable value that holds what an operand does.
    pub(super) fn present(&self, state: &TermState, operand: &MirOperand, result: MirValueId) -> ExecutionCondition {
        self.contents(state, self.operand(state, operand))
            .unwrap_or_else(|| self.opaque_value(result))
            .present()
    }

    /// Returns the term of a new struct or union value.
    pub(super) fn constructed(
        &self,
        state: &TermState,
        construction: &MirConstruction,
        result: MirValueId,
    ) -> Option<ExecutionCondition> {
        let value = self.opaque_value(result);

        let (value, variant) = match construction.target() {
            ConstructionTarget::Struct(_) => (value, None),
            ConstructionTarget::UnionVariant(variant) => (
                ExecutionCondition::new(ExecutionConditionKind::Tagged(variant, Arc::new(value))),
                Some(variant),
            ),
            ConstructionTarget::TypeForm { .. } => return self.boxed(state, construction, result),
        };

        let parts = construction.inputs().iter().filter_map(|input| {
            let part = match (input.input(), variant) {
                (ConstructionInputId::StructField(field), _) => StorageProjection::ProductField(field),
                (ConstructionInputId::UnionPayloadField(field), Some(variant)) => {
                    StorageProjection::ActiveUnionPayloadField { variant, field }
                }
                _ => return None,
            };

            Some((part, input.value()))
        });

        Some(self.with_parts(state, value, parts))
    }

    /// Returns the term of a new box, whose storage holds its first input. The elements of a box with a slice are what
    /// the input holds, but the slice itself is another value.
    fn boxed(
        &self,
        state: &TermState,
        construction: &MirConstruction,
        result: MirValueId,
    ) -> Option<ExecutionCondition> {
        let TypeData::OwnedIndirection { target, .. } = self.constants.type_data(self.value_type(result)) else {
            return None;
        };

        let held = construction.inputs().iter().find(|input| input.ordinal() == 0)?.value();

        (self.unit.operand_type(held) == Some(*target))
            .then(|| self.with_parts(state, self.opaque_value(result), [(StorageProjection::OwnedTarget, held)]))
    }

    /// Returns the term of a new tuple, array or nullable value.
    pub(super) fn aggregate(
        &self,
        state: &TermState,
        aggregate: &MirAggregate,
        result: MirValueId,
    ) -> Option<ExecutionCondition> {
        let part = match aggregate.kind() {
            MirAggregateKind::Tuple => StorageProjection::TupleElement,
            MirAggregateKind::Array => StorageProjection::ElementFromStart,
            MirAggregateKind::NullablePresent => {
                return Some(self.present(state, &aggregate.operands()[0], result));
            }
            MirAggregateKind::RepeatedArray | MirAggregateKind::Range => return None,
        };

        let parts = (0..).map(|position| part(SymbolOrdinal::new(position)));

        Some(self.with_parts(state, self.opaque_value(result), parts.zip(aggregate.operands())))
    }

    /// Returns the term of a new value with parts that hold what these operands do.
    fn with_parts<'a>(
        &self,
        state: &TermState,
        value: ExecutionCondition,
        parts: impl IntoIterator<Item = (StorageProjection, &'a MirOperand)>,
    ) -> ExecutionCondition {
        let parts = parts
            .into_iter()
            .filter_map(|(part, operand)| Some((part, self.contents(state, self.operand(state, operand))?)))
            .collect();

        ExecutionCondition::constructed(value, parts)
    }

    /// Returns the term that a part of a value gets when it takes what has this term. A borrow of a place behind a
    /// reference becomes what that place holds now.
    pub(super) fn contents(&self, state: &TermState, term: ExecutionCondition) -> Option<ExecutionCondition> {
        let term = match term.kind() {
            ExecutionConditionKind::BodyValue(BodyValueName::Reborrow(_), _) => self.observed(state, term),
            ExecutionConditionKind::BodyValue(BodyValueName::ReborrowAddress(_), _) => return None,
            _ => term,
        };

        (!term.is_unknown()).then_some(term)
    }
}
