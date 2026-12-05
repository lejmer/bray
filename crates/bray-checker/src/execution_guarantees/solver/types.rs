use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundExpressionId, BoundOperator, CheckedExpressionTypes, StorageProjection};
use bray_compiler_known::RepresentationRole;
use bray_symbols::{ConstantValueData, ConstantValueKind, TypeData, TypeId};
use num_bigint::BigInt;

use super::super::place::{PlaceRoot, ValueOrigin};
use super::super::{ExecutionCondition, ExecutionConditionKind as K, ValueName};
use super::range::Range;
use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

/// A type whose values the proof rules know something about.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum ScalarType {
    Boolean,
    /// A `char` counts as the integer of its code point.
    Integer(Range),
}

/// The types of the values that conditions in one body can mention.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ValueTypes {
    pub(crate) names: BTreeMap<ValueName, TypeId>,
    pub(crate) expressions: Option<CheckedExpressionTypes>,
    /// Operations with exact integers. Their results can be outside their type's range.
    pub(crate) exact: BTreeSet<BoundExpressionId>,
    pub(crate) result: Option<TypeId>,
    /// The types of components by the type that has them.
    pub(crate) parts: BTreeMap<(TypeId, StorageProjection), TypeId>,
    pub(crate) scalars: BTreeMap<TypeId, ScalarType>,
}

// Everything that one analysis publishes shares its types, so most comparisons end at the address.
impl Ord for ValueTypes {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        fn parts(types: &ValueTypes) -> impl Ord {
            (&types.names, &types.expressions, &types.exact, types.result, &types.parts, &types.scalars)
        }

        if std::ptr::eq(self, other) { std::cmp::Ordering::Equal } else { parts(self).cmp(&parts(other)) }
    }
}

impl PartialOrd for ValueTypes {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}

impl std::hash::Hash for ValueTypes {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (self.expressions.as_ref().map(CheckedExpressionTypes::unit), self.names.len()).hash(state);
    }
}

impl ValueTypes {
    /// Adds types with everything that these components can select from them.
    pub(crate) fn add_parts<C: CheckerRequestContext + ?Sized>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        types: BTreeSet<TypeId>,
        parts: impl IntoIterator<Item = StorageProjection>,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let mut fields = BTreeMap::<_, Vec<_>>::new();

        for part in parts.into_iter().map(any_element).collect::<BTreeSet<_>>() {
            let owner = match part {
                StorageProjection::ProductField(field) =>
                    request.context().struct_field(field)?.map(|field| field.containing_symbol()),
                StorageProjection::ActiveUnionPayloadField { variant, .. } =>
                    request.context().union_variant(variant)?.map(|variant| variant.containing_symbol()),
                StorageProjection::SliceRange { .. } => continue,
                _ => None,
            };

            fields.entry(owner).or_default().push(part);
        }

        let mut pending = types.into_iter().collect::<Vec<_>>();
        let mut known = BTreeSet::new();

        while let Some(ty) = pending.pop() {
            if !known.insert(ty) { continue; }

            match crate::representation::type_representation(request, ty) {
                Some(RepresentationRole::ScalarBool) => { self.scalars.insert(ty, ScalarType::Boolean); }
                Some(RepresentationRole::ScalarChar) => {
                    let range = Range::new(BigInt::ZERO, u32::from(char::MAX).into());

                    self.scalars.insert(ty, ScalarType::Integer(range));
                }
                Some(_) => if let Some(range) = crate::representation::integer_range(request, ty) {
                    self.scalars.insert(ty, ScalarType::Integer(range));
                },
                None => {}
            }

            let owner = match request.semantic_values().type_data(request.semantic_values().unborrowed_type(ty)) {
                TypeData::Named { definition, .. } => Some(Some(definition.into_any())),
                _ => None,
            };

            for part in owner.iter().chain([&None]).filter_map(|owner| fields.get(owner)).flatten() {
                let part_type = crate::storage::projected_storage_type(request, ty, *part)?.into_parts().0;

                if let Some(part_type) = part_type.map(|ty| request.semantic_values().unborrowed_type(ty)) {
                    self.parts.insert((ty, *part), part_type);
                    pending.push(part_type);
                }
            }
        }

        Ok(())
    }

    pub(crate) fn type_of(&self, value: &ExecutionCondition) -> Option<TypeId> {
        match value.kind() {
            K::CapturedValue { value, .. } | K::DeferredValue { value, .. } | K::ScalarValue(value)
            | K::PostState(_, value) => self.type_of(value),
            K::Result => self.result,
            K::Input(name) => self.named(name),
            K::Joined(_, place) => self.named(&ValueName::initial(place)),
            K::Projection(part, owner) => value.selector_name().and_then(|name| self.names.get(&name).copied())
                .or_else(|| self.part(self.type_of(owner)?, *part)),
            K::Call(_, _, _, _, returned) => returned.map(|returned| returned.ty),
            K::Expression(expression) => self.expressions.as_ref()?.expression(*expression).map(|result| result.ty()),
            K::Literal(value) => Some(value.ty()),
            _ => None,
        }
    }

    fn named(&self, name: &ValueName) -> Option<TypeId> {
        self.names.get(name).copied().or_else(|| match &name.root {
            _ if !name.projections.is_empty() => {
                let root = ValueName { root: name.root.clone(), projections: Arc::default() };

                name.projections.iter().try_fold(self.named(&root)?, |owner, part| self.part(owner, *part))
            }
            ValueOrigin::Initial(PlaceRoot::Pointee { ty, .. }) => Some(*ty),
            ValueOrigin::FrameInput { source, .. } => self.type_of(source),
            _ => None,
        })
    }

    fn part(&self, owner: TypeId, part: StorageProjection) -> Option<TypeId> {
        self.parts.get(&(owner, any_element(part))).copied()
    }

    fn scalar(&self, value: &ExecutionCondition) -> Option<&ScalarType> {
        self.scalars.get(&self.type_of(value.computed_value())?)
    }

    /// The integers that a value's type contains.
    pub(crate) fn range(&self, value: &ExecutionCondition) -> Option<&Range> {
        match self.scalar(value) {
            _ if matches!(value.computed_value().kind(), K::Expression(id) if self.exact.contains(id)) => None,
            Some(ScalarType::Integer(range)) => Some(range),
            _ => None,
        }
    }

    pub(super) fn is_integer(&self, value: &ExecutionCondition) -> bool {
        match value.computed_value().kind() {
            K::Literal(value) => literal_integer(value).is_some(),
            // The exponent and the shift count can have another type.
            K::Operation(BoundOperator::Exponentiate | BoundOperator::ShiftLeft | BoundOperator::ShiftRight, operands) =>
                self.is_integer(&operands[0]),
            // Long calculations nest in the first operand.
            K::Operation(operator, operands) => is_arithmetic(*operator)
                && operands.iter().rev().any(|operand| self.is_integer(operand)),
            _ => matches!(self.scalar(value), Some(ScalarType::Integer(_))),
        }
    }

    /// The literal for a number that a value has.
    pub(super) fn literal(&self, value: &ExecutionCondition, number: &BigInt) -> Option<ExecutionCondition> {
        let ty = value.observations().find_map(|value| self.type_of(value.computed_value()))?;

        let number = match self.scalars.get(&ty) {
            Some(ScalarType::Integer(_)) => ConstantValueKind::Integer(crate::constant::from_big_integer(number.clone())),
            _ => return None,
        };

        Some(ExecutionCondition::new(K::Literal(Arc::new(ConstantValueData::new(ty, number)))))
    }

    /// The integers of the type in which an operation calculates.
    pub(super) fn operation_range(&self, value: &ExecutionCondition) -> Option<&Range> {
        match value.computed_value().kind() {
            K::Operation(BoundOperator::Exponentiate | BoundOperator::ShiftLeft | BoundOperator::ShiftRight, operands) =>
                self.operation_range(&operands[0]),
            K::Operation(_, operands) => operands.iter().rev().find_map(|operand| self.operation_range(operand)),
            _ => match self.scalar(value)? {
                ScalarType::Integer(range) => Some(range),
                ScalarType::Boolean => None,
            },
        }
    }

    pub(super) fn is_boolean(&self, value: &ExecutionCondition) -> bool {
        match value.computed_value().kind() {
            K::Boolean(_) | K::Predicate(..) | K::VariantTest(..) | K::Trusted(_) | K::Entry { .. } => true,
            K::Operation(operator, _) => !is_arithmetic(*operator),
            _ => matches!(self.scalar(value), Some(ScalarType::Boolean)),
        }
    }
}

pub(super) fn literal_integer(value: &ConstantValueData) -> Option<BigInt> {
    match value.kind() {
        ConstantValueKind::Integer(value) => Some(crate::constant::to_big_integer(value)),
        ConstantValueKind::Character(value) => Some(u32::from(*value).into()),
        _ => None,
    }
}

/// All elements of a sequence have the same type.
pub(crate) const fn any_element(part: StorageProjection) -> StorageProjection {
    match part {
        StorageProjection::Element(_) | StorageProjection::ElementFromInput(_) | StorageProjection::ElementFromStart(_)
        | StorageProjection::ElementFromEnd(_) => StorageProjection::AnyElement,
        part => part,
    }
}

pub(super) const fn is_arithmetic(operator: BoundOperator) -> bool {
    !matches!(operator, BoundOperator::LogicalNot | BoundOperator::LogicalAnd | BoundOperator::LogicalOr
        | BoundOperator::Equal | BoundOperator::NotEqual | BoundOperator::Less | BoundOperator::LessEqual
        | BoundOperator::Greater | BoundOperator::GreaterEqual)
}
