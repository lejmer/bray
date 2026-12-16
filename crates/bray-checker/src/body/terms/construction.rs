use std::sync::Arc;

use bray_bound_tree::{ConstructionInputId, ConstructionTarget, ConversionTarget, StorageProjection};
use bray_ir::{
    MirAggregate, MirAggregateKind, MirConstruction, MirOperand, MirOperation, MirOperationKind, MirValueId,
};
use bray_symbols::{SymbolOrdinal, TypeData};

use super::analysis::{TermAnalysis, TermState};
use super::names::BodyValueName;
use crate::body::parts::with_elements;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Returns the parts of the value that an operation creates.
pub(in crate::body) fn created_parts(operation: &MirOperation) -> Vec<StorageProjection> {
    match operation.kind() {
        MirOperationKind::Construct(construction) => {
            let target = construction.target();

            construction
                .inputs()
                .iter()
                .filter_map(|input| constructed_part(target, input.input()))
                .chain(matches!(target, ConstructionTarget::TypeForm { .. }).then_some(StorageProjection::OwnedTarget))
                .collect()
        }
        MirOperationKind::Aggregate(aggregate) => match aggregate.kind() {
            MirAggregateKind::NullablePresent => vec![StorageProjection::NullableValue],
            kind => aggregate_part(kind)
                .map(|part| (0..).map(part).take(aggregate.operands().len()).collect())
                .unwrap_or_default(),
        },
        MirOperationKind::Convert { conversion, .. } if *conversion.target() == ConversionTarget::NullablePresent => {
            vec![StorageProjection::NullableValue]
        }
        _ => Vec::new(),
    }
}

/// Returns the part of a new struct or union value that an input fills.
fn constructed_part(target: ConstructionTarget, input: ConstructionInputId) -> Option<StorageProjection> {
    match (input, target) {
        (ConstructionInputId::StructField(field), _) => Some(StorageProjection::ProductField(field)),
        (ConstructionInputId::UnionPayloadField(field), ConstructionTarget::UnionVariant(variant)) => {
            Some(StorageProjection::ActiveUnionPayloadField { variant, field })
        }
        _ => None,
    }
}

/// Returns how the parts of a new tuple or array follow from their positions.
fn aggregate_part(kind: MirAggregateKind) -> Option<fn(u32) -> StorageProjection> {
    match kind {
        MirAggregateKind::Tuple => Some(|position| StorageProjection::TupleElement(SymbolOrdinal::new(position))),
        MirAggregateKind::Array => Some(|position| StorageProjection::ElementFromStart(SymbolOrdinal::new(position))),
        MirAggregateKind::NullablePresent | MirAggregateKind::RepeatedArray | MirAggregateKind::Range => None,
    }
}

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

        let value = match construction.target() {
            ConstructionTarget::Struct(_) => value,
            ConstructionTarget::UnionVariant(variant) => {
                ExecutionCondition::new(ExecutionConditionKind::Tagged(variant, Arc::new(value)))
            }
            ConstructionTarget::TypeForm { .. } => return self.boxed(state, construction, result),
        };

        let parts = construction
            .inputs()
            .iter()
            .filter_map(|input| Some((constructed_part(construction.target(), input.input())?, input.value())));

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
        match aggregate.kind() {
            MirAggregateKind::NullablePresent => return Some(self.present(state, &aggregate.operands()[0], result)),
            MirAggregateKind::RepeatedArray => return self.repeated(state, aggregate, result),
            MirAggregateKind::Tuple | MirAggregateKind::Array | MirAggregateKind::Range => {}
        }

        let parts = (0..).map(aggregate_part(aggregate.kind())?);

        Some(self.with_parts(state, self.opaque_value(result), parts.zip(aggregate.operands())))
    }

    /// Returns the term of a new repeated array, whose elements are all what its one operand holds.
    fn repeated(&self, state: &TermState, aggregate: &MirAggregate, result: MirValueId) -> Option<ExecutionCondition> {
        let [element] = aggregate.operands() else {
            panic!("a repeated array has one operand, found {}", aggregate.operands().len())
        };

        let element = self.contents(state, self.operand(state, element))?;

        Some(with_elements(&self.opaque_value(result), ExecutionCondition::repeated(element)))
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
