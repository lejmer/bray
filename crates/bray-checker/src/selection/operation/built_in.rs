use bray_bound_tree::BoundOperator;
use bray_compiler_known::{
    CompilerKnownDeclarationKey, CompilerKnownOperationRole, IntegerRepresentation, NumericRepresentationKind,
    RepresentationRole,
};
use bray_symbols::{
    ConstantValueData, ConstantValueId, ConstantValueKind, GenericArgument, TraitApplicationId,
    TraitConstantMemberSymbolId, TraitTypeMemberSymbolId, TypeId,
};

use crate::CheckerRequestContext;
use crate::representation::{representation_type_for_context, type_representation_for_context};

use super::conversion::built_in_conversion_plan_for_context;

/// Returns the compiler-defined operation that satisfies one trait application.
///
/// `None` leaves the requirement available for ordinary implementation selection.
pub fn built_in_trait_operation<C>(
    request: &C,
    subject: TypeId,
    application: TraitApplicationId,
) -> Option<CompilerKnownOperationRole>
where
    C: CheckerRequestContext + ?Sized,
{
    let application = request.semantic_values().trait_application_data(application);

    let contract = CompilerKnownOperationRole::ALL
        .iter()
        .filter_map(|role| request.available_compiler_known_symbols().operation_contract(*role))
        .find(|contract| contract.trait_definition() == application.definition())?;

    let substitution = request.semantic_values().generic_substitution_data(application.substitution());

    if contract.role() == CompilerKnownOperationRole::PlainConversion {
        let [binding] = substitution.bindings() else {
            panic!(
                "Canonical semantic value construction or lookup failed without an available store cause. in built_in_trait_operation"
            );
        };

        let GenericArgument::Type(target) = binding.argument() else {
            panic!(
                "Canonical semantic value construction or lookup failed without an available store cause. in built_in_trait_operation"
            );
        };

        let conversion = built_in_conversion_plan_for_context(request, subject, target);

        return conversion.map(|_| contract.role());
    }

    let role = type_representation_for_context(request, subject);

    let operands_match = match substitution.bindings() {
        [] => true,
        [binding] => {
            matches!(binding.argument(), GenericArgument::Type(operand) if operand == subject)
        }
        _ => false,
    };

    // The operator traits of integers have built-in implementations in the catalog, which check the operators'
    // requirements.
    let built_in = role.is_some_and(|role| {
        representation_supports_operation(role, contract.role())
            && (role.integer_representation().is_none()
                || matches!(
                    contract.role(),
                    CompilerKnownOperationRole::Equality | CompilerKnownOperationRole::Comparison
                ))
    });

    (operands_match && built_in).then_some(contract.role())
}

/// Returns whether the target representation supplies one source operator directly. `unary` selects the prefix form of
/// `-`.
pub fn built_in_operator_supported<C>(request: &C, subject: TypeId, operator: BoundOperator, unary: bool) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    type_representation_for_context(request, subject)
        .is_some_and(|role| representation_supports_operator(role, operator, unary))
}

/// Resolves a compiler-defined type-valued operation result when one applies.
pub fn built_in_operation_result_type<C>(
    request: &C,
    subject: TypeId,
    application: TraitApplicationId,
    member: TraitTypeMemberSymbolId,
) -> Option<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    let application_data = request.semantic_values().trait_application_data(application);

    let contract = CompilerKnownOperationRole::ALL
        .iter()
        .filter_map(|role| request.available_compiler_known_symbols().operation_contract(*role))
        .find(|contract| contract.trait_definition() == application_data.definition())?;

    if contract.result_type_member() != Some(member)
        || built_in_trait_operation(request, subject, application).is_none()
    {
        return None;
    }

    Some(subject)
}

/// Returns the value of a trait constant in a built-in implementation, when one applies.
///
/// `Comparable.TOTAL_ORDER` is `false` for reals, which have no order for NaN, and `true` for every other built-in
/// comparison.
pub fn built_in_trait_constant<C>(
    request: &C,
    subject: TypeId,
    application: TraitApplicationId,
    member: TraitConstantMemberSymbolId,
) -> Option<ConstantValueId>
where
    C: CheckerRequestContext + ?Sized,
{
    if !is_total_order(request, member)
        || built_in_trait_operation(request, subject, application) != Some(CompilerKnownOperationRole::Comparison)
    {
        return None;
    }

    let total = type_representation_for_context(request, subject)
        .is_some_and(|role| role.numeric_kind() != Some(NumericRepresentationKind::Real));

    Some(boolean_value(request, total))
}

/// Returns the default of a built-in trait constant, which an implementation has when it doesn't set the constant.
///
/// `Comparable.TOTAL_ORDER` defaults to `true`.
pub fn built_in_trait_constant_default<C>(request: &C, member: TraitConstantMemberSymbolId) -> Option<ConstantValueId>
where
    C: CheckerRequestContext + ?Sized,
{
    is_total_order(request, member).then(|| boolean_value(request, true))
}

fn is_total_order<C>(request: &C, member: TraitConstantMemberSymbolId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let key = CompilerKnownDeclarationKey::try_new("ComparableTotalOrder").expect("the TOTAL_ORDER key is valid");

    request
        .available_compiler_known_symbols()
        .declaration_symbol::<TraitConstantMemberSymbolId>(&key)
        == Some(member)
}

fn boolean_value<C>(request: &C, value: bool) -> ConstantValueId
where
    C: CheckerRequestContext + ?Sized,
{
    let boolean = representation_type_for_context(request, RepresentationRole::ScalarBool);

    request
        .semantic_values()
        .intern_constant_value(ConstantValueData::new(boolean, ConstantValueKind::Boolean(value)))
        .unwrap_or_else(|error| panic!("a built-in boolean constant must intern: {error:?}"))
}

/// Returns whether a representation supplies one source operator directly. `unary` selects the prefix form of `-`.
pub(crate) const fn representation_supports_operator(
    role: RepresentationRole,
    operator: BoundOperator,
    unary: bool,
) -> bool {
    if matches!(operator, BoundOperator::Equal | BoundOperator::NotEqual) && matches!(role, RepresentationRole::String)
    {
        return true;
    }

    match operator {
        BoundOperator::LogicalNot | BoundOperator::LogicalAnd | BoundOperator::LogicalOr => {
            matches!(role, RepresentationRole::ScalarBool)
        }
        BoundOperator::MatrixMultiply => false,
        BoundOperator::Add => representation_supports_operation(role, CompilerKnownOperationRole::BinaryAdd),
        BoundOperator::Subtract if unary => {
            representation_supports_operation(role, CompilerKnownOperationRole::UnaryNegate)
        }
        BoundOperator::Subtract => representation_supports_operation(role, CompilerKnownOperationRole::BinarySubtract),
        BoundOperator::Multiply => representation_supports_operation(role, CompilerKnownOperationRole::BinaryMultiply),
        BoundOperator::Divide => representation_supports_operation(role, CompilerKnownOperationRole::BinaryDivide),
        BoundOperator::Remainder => {
            representation_supports_operation(role, CompilerKnownOperationRole::BinaryRemainder)
        }
        BoundOperator::Exponentiate => {
            representation_supports_operation(role, CompilerKnownOperationRole::BinaryExponentiate)
        }
        BoundOperator::BitwiseNot => representation_supports_operation(role, CompilerKnownOperationRole::UnaryBitNot),
        BoundOperator::BitwiseAnd => representation_supports_operation(role, CompilerKnownOperationRole::BinaryBitAnd),
        BoundOperator::BitwiseOr => representation_supports_operation(role, CompilerKnownOperationRole::BinaryBitOr),
        BoundOperator::BitwiseXor => representation_supports_operation(role, CompilerKnownOperationRole::BinaryBitXor),
        BoundOperator::ShiftLeft => {
            representation_supports_operation(role, CompilerKnownOperationRole::BinaryShiftLeft)
        }
        BoundOperator::ShiftRight => {
            representation_supports_operation(role, CompilerKnownOperationRole::BinaryShiftRight)
        }
        BoundOperator::Equal | BoundOperator::NotEqual => {
            representation_supports_operation(role, CompilerKnownOperationRole::Equality)
        }
        BoundOperator::Less | BoundOperator::LessEqual | BoundOperator::Greater | BoundOperator::GreaterEqual => {
            representation_supports_operation(role, CompilerKnownOperationRole::Comparison)
        }
    }
}

const fn representation_supports_operation(role: RepresentationRole, operation: CompilerKnownOperationRole) -> bool {
    match operation {
        CompilerKnownOperationRole::BinaryAdd
        | CompilerKnownOperationRole::BinarySubtract
        | CompilerKnownOperationRole::BinaryMultiply
        | CompilerKnownOperationRole::BinaryDivide
        | CompilerKnownOperationRole::BinaryExponentiate => role.numeric_kind().is_some(),
        // Unsigned types have no `-`.
        CompilerKnownOperationRole::UnaryNegate => {
            matches!(
                role.integer_representation(),
                Some(IntegerRepresentation::Signed(_) | IntegerRepresentation::TargetSigned)
            ) || matches!(
                role.numeric_kind(),
                Some(NumericRepresentationKind::Real | NumericRepresentationKind::Complex)
            )
        }
        CompilerKnownOperationRole::BinaryRemainder => {
            matches!(role.numeric_kind(), Some(NumericRepresentationKind::Integer))
        }
        CompilerKnownOperationRole::UnaryBitNot
        | CompilerKnownOperationRole::BinaryBitAnd
        | CompilerKnownOperationRole::BinaryBitOr
        | CompilerKnownOperationRole::BinaryBitXor
        | CompilerKnownOperationRole::BinaryShiftLeft
        | CompilerKnownOperationRole::BinaryShiftRight => {
            matches!(role.numeric_kind(), Some(NumericRepresentationKind::Integer))
        }
        CompilerKnownOperationRole::Equality => {
            role.numeric_kind().is_some()
                || matches!(role, RepresentationRole::ScalarBool | RepresentationRole::ScalarChar)
        }
        CompilerKnownOperationRole::Comparison => {
            matches!(
                role.numeric_kind(),
                Some(NumericRepresentationKind::Integer | NumericRepresentationKind::Real)
            ) || matches!(role, RepresentationRole::ScalarBool | RepresentationRole::ScalarChar)
        }
        CompilerKnownOperationRole::BinaryMatrixMultiply
        | CompilerKnownOperationRole::PlainConversion
        | CompilerKnownOperationRole::ElementIndex
        | CompilerKnownOperationRole::MutableElementIndex
        | CompilerKnownOperationRole::SliceIndex
        | CompilerKnownOperationRole::MutableSliceIndex
        | CompilerKnownOperationRole::BoxConstruction => false,
    }
}

#[cfg(test)]
mod tests {
    use bray_compiler_known::{CompilerKnownOperationRole, RepresentationRole};

    use super::representation_supports_operation;

    #[test]
    fn string_trait_satisfaction_requires_standard_library_implementations() {
        assert!(!representation_supports_operation(
            RepresentationRole::String,
            CompilerKnownOperationRole::Equality,
        ));

        assert!(!representation_supports_operation(
            RepresentationRole::String,
            CompilerKnownOperationRole::Comparison,
        ));

        assert!(representation_supports_operation(
            RepresentationRole::ScalarChar,
            CompilerKnownOperationRole::Equality,
        ));

        assert!(representation_supports_operation(
            RepresentationRole::ScalarChar,
            CompilerKnownOperationRole::Comparison,
        ));

        assert!(representation_supports_operation(
            RepresentationRole::ScalarBool,
            CompilerKnownOperationRole::Comparison,
        ));
    }

    #[test]
    fn concrete_string_equality_remains_a_direct_operator() {
        assert!(super::representation_supports_operator(
            RepresentationRole::String,
            bray_bound_tree::BoundOperator::Equal,
            false,
        ));

        assert!(super::representation_supports_operator(
            RepresentationRole::String,
            bray_bound_tree::BoundOperator::NotEqual,
            false,
        ));

        assert!(!super::representation_supports_operator(
            RepresentationRole::String,
            bray_bound_tree::BoundOperator::Less,
            false,
        ));
    }
}
