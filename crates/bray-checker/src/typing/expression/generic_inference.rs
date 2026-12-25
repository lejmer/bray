use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{BoundExpression, BoundExpressionId, CheckedExpressionTypes};
use bray_compiler_known::RepresentationRole;
use bray_symbols::{
    ConstantTermData, ConstantTermId, GenericArgument, GenericParameterSymbolId, GenericSubstitutionId,
    InferredChoices, SatisfiedConstraint, TypeData, TypeId,
};

use crate::representation::representation_type;
use crate::typing::inference::{is_absence, is_never, makes_present_value, possible_values};
use crate::{CallableCandidate, CheckerRequestContext, CheckerUnitView};

/// The generic arguments that the arguments of a call select.
#[derive(Default, Eq, PartialEq)]
pub(super) struct InferredArguments {
    pub(super) arguments: Vec<GenericArgument>,
    /// What satisfies the trait constraints of the callable, where the types of the arguments state it.
    pub(super) choices: Vec<SatisfiedConstraint>,
}

/// Why the arguments of a call don't select every generic argument that the call leaves out.
#[derive(Clone, Copy, Debug)]
pub(super) enum InferenceFailure {
    /// An argument still has no type, so it can't select anything.
    UntypedArgument,
    /// No argument selects this generic parameter.
    Undecided(GenericParameterSymbolId),
    /// An argument has another form than its parameter, such as a number for a parameter that takes an array.
    Unmatched {
        argument: BoundExpressionId,
        parameter: TypeId,
        actual: TypeId,
    },
}

pub(super) fn infer_call_generic_arguments<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    candidate: &CallableCandidate,
    parameters: &[GenericParameterSymbolId],
    types: &CheckedExpressionTypes,
    is_final: bool,
) -> Result<InferredArguments, InferenceFailure>
where
    C: CheckerRequestContext + ?Sized,
{
    if parameters.is_empty() {
        return Ok(InferredArguments::default());
    }

    let Some(BoundExpression::Call(call)) = request.view().expression(expression) else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in infer_call_generic_arguments"
        );
    };

    let callable = request.semantic_values().type_data(candidate.callable_type());

    let TypeData::Callable(callable) = callable else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in infer_call_generic_arguments"
        );
    };

    let parameter_indices = crate::typing::selection::map_argument_parameter_indices(
        call.arguments(),
        callable.parameters(),
        callable.is_variadic(),
    )
    .ok_or(InferenceFailure::UntypedArgument)?;

    let inferable = parameters.iter().copied().collect::<BTreeSet<_>>();
    let mut inference = GenericArgumentInference::new(request, inferable);
    let mut without_value = Vec::new();
    let mut has_untyped = false;
    let mut unmatched = None;

    for (argument, parameter_index) in call.arguments().iter().zip(parameter_indices) {
        let Some(parameter_index) = parameter_index else {
            continue;
        };

        let Some(parameter) = callable.parameters().get(parameter_index) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in infer_call_generic_arguments"
            );
        };

        let actual_types = argument_types(request, types, argument.expression(), is_final);

        if let Some(actual) = types.expression(argument.expression())
            && actual_types.is_empty()
            && is_never(request, actual)
        {
            without_value.push((parameter.ty(), actual.ty()));
        } else {
            has_untyped |= actual_types.is_empty();
        }

        // The first argument that selects a generic argument decides it. The check of the call compares the others.
        let is_single = actual_types.len() == 1;

        for actual in actual_types {
            if !inference.infer_argument(parameter.ty(), actual) {
                // The values of one argument can differ from each other, which has its own error.
                if !is_single {
                    return Err(InferenceFailure::UntypedArgument);
                }

                unmatched.get_or_insert(InferenceFailure::Unmatched {
                    argument: argument.expression(),
                    parameter: parameter.ty(),
                    actual,
                });
            }
        }
    }

    // An argument that never returns fits whatever the other arguments select, so it only selects what they leave open.
    if is_final {
        for (expected, never) in without_value {
            inference.infer_argument(expected, never);
        }
    }

    let arguments = parameters
        .iter()
        .map(|parameter| {
            inference.arguments.get(parameter).copied().ok_or_else(|| {
                unmatched.unwrap_or(if has_untyped {
                    InferenceFailure::UntypedArgument
                } else {
                    InferenceFailure::Undecided(*parameter)
                })
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(InferredArguments {
        arguments,
        choices: inference.choices.into_choices().collect(),
    })
}

/// Returns the type of an argument, or the types of the function names and lambdas that it can have as its value while it
/// has no type itself. The type is open while a value can still get a nullable type, which ends once types are final.
fn argument_types<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    argument: BoundExpressionId,
    is_final: bool,
) -> Vec<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(actual) = types.given_value(argument) else {
        return Vec::new();
    };

    let values = possible_values(request, types, argument);

    if actual.is_recovered() || is_never(request, actual) {
        // The other values, such as `none`, have no type by themselves, and one that never returns selects nothing.
        return values
            .into_iter()
            .filter(|(value, ty)| {
                !ty.is_recovered()
                    && !is_never(request, *ty)
                    && (!actual.is_recovered() || types.takes_callable_type(*value))
            })
            .map(|(_, ty)| ty.ty())
            .collect();
    }

    let is_open = !is_final
        && values.into_iter().any(|(value, ty)| {
            ty.is_recovered()
                && !is_absence(request, value)
                && !types.takes_callable_type(value)
                && !makes_present_value(request, value)
        });

    if is_open {
        Vec::new()
    } else {
        vec![actual.ty()]
    }
}

struct GenericArgumentInference<'request, C>
where
    C: CheckerRequestContext + ?Sized,
{
    request: CheckerUnitView<'request, C>,
    inferable: BTreeSet<GenericParameterSymbolId>,
    arguments: BTreeMap<GenericParameterSymbolId, GenericArgument>,
    choices: InferredChoices,
}

impl<'request, C> GenericArgumentInference<'request, C>
where
    C: CheckerRequestContext + ?Sized,
{
    fn new(request: CheckerUnitView<'request, C>, inferable: BTreeSet<GenericParameterSymbolId>) -> Self {
        Self {
            request,
            inferable,
            arguments: BTreeMap::new(),
            choices: InferredChoices::default(),
        }
    }

    /// Infers what an argument selects for its parameter. A present value can fill a nullable parameter.
    fn infer_argument(&mut self, parameter: TypeId, actual: TypeId) -> bool {
        let values = self.request.semantic_values();

        let expected = match values.type_data(parameter) {
            TypeData::Nullable(contained) if !matches!(values.type_data(actual), TypeData::Nullable(_)) => *contained,
            _ => parameter,
        };

        self.infer_type(expected, actual)
    }

    fn infer_type(&mut self, expected: TypeId, actual: TypeId) -> bool {
        let expected_data = self.request.semantic_values().type_data(expected);

        if let TypeData::TypeParameter(parameter) = expected_data {
            let parameter = GenericParameterSymbolId::Type(*parameter);

            if self.inferable.contains(&parameter) {
                return self.record(parameter, GenericArgument::Type(actual));
            }
        }

        let actual_data = self.request.semantic_values().type_data(actual);

        match (expected_data, actual_data) {
            (
                TypeData::Named {
                    definition: expected_definition,
                    substitution: expected_substitution,
                },
                TypeData::Named {
                    definition: actual_definition,
                    substitution: actual_substitution,
                },
            ) if expected_definition == actual_definition => {
                self.infer_substitution(*expected_substitution, *actual_substitution)
            }
            (TypeData::Tuple(expected), TypeData::Tuple(actual)) if expected.len() == actual.len() => {
                self.infer_types(expected, actual)
            }
            (
                TypeData::Array { element: expected_element, length: expected_length },
                TypeData::Array { element: actual_element, length: actual_length },
            ) => {
                self.infer_type(*expected_element, *actual_element)
                    && self.infer_constant(*expected_length, *actual_length)
            }
            (TypeData::Slice(expected), TypeData::Slice(actual))
            | (TypeData::Generator(expected), TypeData::Generator(actual))
            | (TypeData::Nullable(expected), TypeData::Nullable(actual)) => self.infer_type(*expected, *actual),
            (
                TypeData::Borrow { kind: expected_kind, target: expected_target },
                TypeData::Borrow { kind: actual_kind, target: actual_target },
            ) if expected_kind == actual_kind => self.infer_type(*expected_target, *actual_target),
            (
                TypeData::OwnedIndirection { storage: expected_storage, target: expected_target },
                TypeData::OwnedIndirection { storage: actual_storage, target: actual_target },
            ) => {
                self.infer_type(*expected_storage, *actual_storage) && self.infer_type(*expected_target, *actual_target)
            }
            (TypeData::Callable(expected), TypeData::Callable(actual))
                if expected.parameters().len() == actual.parameters().len()
                    && expected.is_variadic() == actual.is_variadic()
                    && expected.constness() == actual.constness()
                    && expected.execution() == actual.execution()
                    && expected.trust() == actual.trust()
                    && expected.abi() == actual.abi() =>
            {
                // Whether a parameter is `mut` matters only to the body, as in a conversion of the callable.
                for (expected, actual) in expected.parameters().iter().zip(actual.parameters()) {
                    if expected.name() != actual.name()
                        || expected.position() != actual.position()
                        || !self.infer_type(expected.ty(), actual.ty())
                    {
                        return false;
                    }
                }

                self.infer_type(expected.result(), actual.result())
            }
            (TypeData::TraitView(expected), TypeData::TraitView(actual)) => {
                let expected = self.request.semantic_values().trait_application_data(*expected);
                let actual = self.request.semantic_values().trait_application_data(*actual);

                expected.definition() == actual.definition()
                    && self.infer_substitution(expected.substitution(), actual.substitution())
            }
            // A type that is equal to the expected one can still name an inferable parameter: a generic callable calls
            // itself with its own parameters.
            _ => expected == actual,
        }
    }

    fn infer_types(&mut self, expected: &[TypeId], actual: &[TypeId]) -> bool {
        for (expected, actual) in expected.iter().copied().zip(actual.iter().copied()) {
            if !self.infer_type(expected, actual) {
                return false;
            }
        }

        true
    }

    fn infer_substitution(&mut self, expected: GenericSubstitutionId, actual: GenericSubstitutionId) -> bool {
        let expected = self.request.semantic_values().generic_substitution_data(expected);

        let actual = self.request.semantic_values().generic_substitution_data(actual);

        if expected.bindings().len() != actual.bindings().len() {
            return false;
        }

        for (expected, actual) in expected.bindings().iter().zip(actual.bindings()) {
            let matches = match (expected.argument(), actual.argument()) {
                (GenericArgument::Type(expected), GenericArgument::Type(actual)) => self.infer_type(expected, actual),
                (GenericArgument::Constant(expected), GenericArgument::Constant(actual)) => {
                    self.infer_constant(expected, actual)
                }
                _ => false,
            };

            if !matches {
                return false;
            }
        }

        // An argument whose choices differ has another type than the parameter, which the check of the argument reports.
        let _ = self.choices.match_choices(expected.choices(), actual.choices());

        true
    }

    fn infer_constant(&mut self, expected: ConstantTermId, actual: ConstantTermId) -> bool {
        let expected_data = self.request.semantic_values().constant_term_data(expected);

        if let ConstantTermData::Parameter(parameter) = expected_data {
            let parameter = GenericParameterSymbolId::Const(*parameter);

            if self.inferable.contains(&parameter) {
                let usize = representation_type(self.request, RepresentationRole::ScalarUsize);

                let argument = self
                    .request
                    .semantic_values()
                    .constant_argument(actual, usize)
                    .unwrap_or_else(|error| panic!("an inferred constant argument must intern: {error:?}"));

                return self.record(parameter, GenericArgument::Constant(argument));
            }
        }

        expected == actual
    }

    fn record(&mut self, parameter: GenericParameterSymbolId, argument: GenericArgument) -> bool {
        match self.arguments.get(&parameter) {
            Some(current) => *current == argument,
            None => {
                self.arguments.insert(parameter, argument);

                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_bound_tree::BoundUnitId;
    use bray_symbols::{
        GenericArgument, GenericOwnerId, GenericParameterSymbolId, GenericSubstitutionData,
        GenericTypeParameterSymbolId, NamedTypeSymbolId, StructSymbolId, SymbolId, TypeData,
    };

    use super::GenericArgumentInference;
    use crate::CheckerUnitView;
    use crate::test_support::{TestCheckerContext, callable_entry, expression_unit, semantic_values};

    #[test]
    fn nested_named_types_infer_open_type_arguments() {
        let (unit, _) = expression_unit(BoundUnitId::new(507), |_, _| Vec::new());

        let semantic_context = callable_entry(unit.key());
        let context = TestCheckerContext::new(false);

        let request = CheckerUnitView::new(&unit, &semantic_context, &context);

        let values = semantic_values();

        let target_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(1_001));

        let source_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(1_002));

        let named_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(1_003));

        let definition = NamedTypeSymbolId::Struct(StructSymbolId::from_symbol_id(SymbolId::new(1_004)));

        let expected_argument = values
            .intern_type(TypeData::TypeParameter(target_parameter))
            .unwrap_or_else(|error| panic!("target parameter type must intern: {error:?}"));

        let actual_argument = values
            .intern_type(TypeData::TypeParameter(source_parameter))
            .unwrap_or_else(|error| panic!("source parameter type must intern: {error:?}"));

        let owner = GenericOwnerId::try_new(definition.into_any())
            .unwrap_or_else(|| panic!("named type must be a generic owner"));

        let expected_substitution = GenericSubstitutionData::try_new(
            owner,
            [GenericParameterSymbolId::Type(named_parameter)],
            [GenericArgument::Type(expected_argument)],
        )
        .unwrap_or_else(|error| panic!("expected substitution must validate: {error:?}"));

        let expected_substitution = values
            .intern_generic_substitution(expected_substitution)
            .unwrap_or_else(|error| panic!("expected substitution must intern: {error:?}"));

        let actual_substitution = GenericSubstitutionData::try_new(
            owner,
            [GenericParameterSymbolId::Type(named_parameter)],
            [GenericArgument::Type(actual_argument)],
        )
        .unwrap_or_else(|error| panic!("actual substitution must validate: {error:?}"));

        let actual_substitution = values
            .intern_generic_substitution(actual_substitution)
            .unwrap_or_else(|error| panic!("actual substitution must intern: {error:?}"));

        let expected = values
            .intern_type(TypeData::Named { definition, substitution: expected_substitution })
            .unwrap_or_else(|error| panic!("expected named type must intern: {error:?}"));

        let actual = values
            .intern_type(TypeData::Named { definition, substitution: actual_substitution })
            .unwrap_or_else(|error| panic!("actual named type must intern: {error:?}"));

        let target = GenericParameterSymbolId::Type(target_parameter);
        let mut inference = GenericArgumentInference::new(request, BTreeSet::from([target]));

        assert!(inference.infer_type(expected, actual));

        assert_eq!(inference.arguments.get(&target), Some(&GenericArgument::Type(actual_argument)));
    }
}
