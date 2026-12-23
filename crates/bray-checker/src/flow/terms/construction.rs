use std::sync::Arc;

use bray_bound_tree::{ConstructionInputId, ConstructionTarget, ConversionTarget, StorageProjection};
use bray_ir::{
    MirAggregate, MirAggregateKind, MirConstruction, MirConstructionInput, MirOperand, MirOperation, MirOperationKind,
    MirPlace, MirStorageKind, MirValueId,
};
use bray_symbols::{SymbolOrdinal, TypeData, TypeId};

use super::analysis::{Reading, TermAnalysis, TermState};
use super::names::BodyValueName;
use crate::flow::loans::is_behind_reference;
use crate::execution_guarantees::parts::{ELEMENTS, with_elements};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Returns the parts of the value that an operation creates.
pub(in crate::flow) fn created_parts(operation: &MirOperation) -> Vec<StorageProjection> {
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

/// Returns the operands that an operation creates a value from, each with the part of the value that holds it when terms
/// can name it, or `None` for an operation that creates no value from its operands.
pub(in crate::flow) fn created_from(operation: &MirOperation) -> Option<Vec<(Option<StorageProjection>, &MirOperand)>> {
    match operation.kind() {
        MirOperationKind::Construct(construction) => {
            let target = construction.target();

            let part = |input: &MirConstructionInput| match target {
                ConstructionTarget::TypeForm { .. } => (input.ordinal() == 0).then_some(StorageProjection::OwnedTarget),
                _ => constructed_part(target, input.input()),
            };

            Some(construction.inputs().iter().map(|input| (part(input), input.value())).collect())
        }
        MirOperationKind::Aggregate(aggregate) if aggregate.kind() == MirAggregateKind::RepeatedArray => {
            Some(aggregate.operands().iter().map(|operand| (Some(ELEMENTS), operand)).collect())
        }
        MirOperationKind::Aggregate(aggregate) => {
            let part = aggregate_part(aggregate.kind());
            let operands = (0..).zip(aggregate.operands());

            Some(
                operands
                    .map(|(position, operand)| (part.map(|part| part(position)), operand))
                    .collect(),
            )
        }
        _ => None,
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

/// The parts that hold the start and the end of a range. Source can't name them, so terms borrow the names of the two
/// elements of a pair.
pub(in crate::flow) const RANGE_BOUNDS: [StorageProjection; 2] = [
    StorageProjection::TupleElement(SymbolOrdinal::new(0)),
    StorageProjection::TupleElement(SymbolOrdinal::new(1)),
];

/// Returns how the parts of a new tuple, array or range follow from their positions.
fn aggregate_part(kind: MirAggregateKind) -> Option<fn(u32) -> StorageProjection> {
    match kind {
        MirAggregateKind::Tuple | MirAggregateKind::Range => {
            Some(|position| StorageProjection::TupleElement(SymbolOrdinal::new(position)))
        }
        MirAggregateKind::Array => Some(|position| StorageProjection::ElementFromStart(SymbolOrdinal::new(position))),
        MirAggregateKind::NullablePresent | MirAggregateKind::RepeatedArray => None,
    }
}

impl TermAnalysis<'_> {
    /// Returns the term of what a store writes into a place. A temporary that gets a copy of a value of the body only
    /// hands the value on, so it holds the same value with the same owner. A copy of what a reference reaches is a value
    /// of its own.
    pub(super) fn stored(&self, state: &TermState, destination: &MirPlace, value: &MirOperand) -> ExecutionCondition {
        let hands_on = |place: &MirPlace| {
            destination.projections().is_empty()
                && !is_behind_reference(place.projections())
                && self
                    .unit
                    .storage(destination.storage())
                    .is_some_and(|storage| *storage.kind() == MirStorageKind::Temporary)
        };

        match value {
            MirOperand::Copy(place) if hands_on(place) => self.operand(state, &MirOperand::Move(place.clone())),
            value => self.operand(state, value),
        }
    }

    /// Returns the term of a copy of a value. The copy of a reference or of a pointer to a place of the body still leads
    /// to the same place.
    pub(super) fn copied(&self, term: ExecutionCondition, ty: TypeId) -> ExecutionCondition {
        let is_address = matches!(
            term.kind(),
            ExecutionConditionKind::BodyValue(BodyValueName::Address(_) | BodyValueName::ReborrowAddress(_), _)
        );

        if self.reading == Reading::Storage {
            self.without_storage(ty, term)
        } else if self.reading == Reading::Contents || is_address || self.holds_borrows_only(ty) {
            term
        } else {
            ExecutionCondition::unknown()
        }
    }

    /// Whether the values of a type are borrows, or nullables and tuples of them, so that only what they lead to has an
    /// owner.
    fn holds_borrows_only(&self, ty: TypeId) -> bool {
        match self.constants.type_data(ty) {
            TypeData::Borrow { .. } => true,
            TypeData::Nullable(held) => self.holds_borrows_only(*held),
            TypeData::Tuple(elements) => elements.iter().all(|element| self.holds_borrows_only(*element)),
            _ => false,
        }
    }

    /// Returns the term of a nullable value that holds what an operand does.
    pub(super) fn present(&self, state: &TermState, operand: &MirOperand, result: MirValueId) -> ExecutionCondition {
        self.contents(self.operand(state, operand))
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

    /// Returns the term of a new tuple, array, range or nullable value.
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

    /// Returns the term of a method of a trait view, which comes with the address of the viewed value. That address stands
    /// for the view, so the receiver of the call does too. It stays a borrow, because the call can change the value.
    pub(super) fn view_method(&self, state: &TermState, view: &MirOperand, result: MirValueId) -> ExecutionCondition {
        let receiver = StorageProjection::TupleElement(SymbolOrdinal::new(1));

        ExecutionCondition::constructed(self.opaque_value(result), Arc::new([(receiver, self.operand(state, view))]))
    }

    /// Returns the term of a new repeated array, whose elements are all what its one operand holds.
    fn repeated(&self, state: &TermState, aggregate: &MirAggregate, result: MirValueId) -> Option<ExecutionCondition> {
        let [element] = aggregate.operands() else {
            panic!("a repeated array has one operand, found {}", aggregate.operands().len())
        };

        let element = self.contents(self.operand(state, element))?;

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
            .filter_map(|(part, operand)| Some((part, self.contents(self.operand(state, operand))?)))
            .collect();

        ExecutionCondition::constructed(value, parts)
    }

    /// Returns the term that a part of a value gets when it takes what has this term. A borrow keeps its name there. A raw
    /// pointer to a place behind a reference has none.
    pub(super) fn contents(&self, term: ExecutionCondition) -> Option<ExecutionCondition> {
        let is_address = matches!(
            term.kind(),
            ExecutionConditionKind::BodyValue(BodyValueName::ReborrowAddress(_), _)
        );

        (!is_address && !term.is_unknown()).then_some(term)
    }
}
