use std::collections::BTreeSet;

use bray_bound_tree::{
    BoundArgument, CheckedExpressionTypes, ConversionTarget, ExpressionTypeResult, SelectedArgument, SelectedConversion,
};
use bray_symbols::{CallablePosition, CallableSignature, CallableTypeData, TypeData};

use crate::typing::inference::is_never;
use crate::{CheckerQueryResult, CheckerRequestContext, CheckerUnitView};

use super::super::input::{InputMatch, match_input};
use super::super::{CallableCandidate, SelectionCallableArgumentRejection};

use super::applicability::CandidateInput;
use super::select::CallableSelectionMode;

pub(super) enum ArgumentMapping {
    Mapped {
        recovered: bool,
    },
    Rejected(SelectionCallableArgumentRejection),
}

pub(super) fn map_arguments<C>(
    request: CheckerUnitView<'_, C>,
    input: CandidateInput<'_>,
    callable: &CallableTypeData,
    candidate: &CallableCandidate,
    on_argument: &mut impl FnMut(SelectedArgument),
) -> CheckerQueryResult<ArgumentMapping, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let CandidateInput { types, mode, arguments, formed_views, is_final, .. } = input;
    let parameters = callable.parameters();

    let signatures = candidate.declaration_signature().map(CallableSignature::parameters);

    let defaults = candidate.defaults();
    let parameter_borrows = candidate.parameter_borrows();

    let parameter_indices =
        match map_argument_parameter_indices_for_diagnostic(arguments, parameters, callable.is_variadic()) {
            Ok(indices) => indices,
            Err(reason) => return Ok(ArgumentMapping::Rejected(reason)),
        };

    let mut supplied = vec![None; parameters.len()];
    let mut recovered = false;

    for (source_ordinal, (argument, parameter_index)) in arguments.iter().zip(parameter_indices).enumerate() {
        let actual = expression_type(types, argument.expression());

        recovered |= argument.is_recovered();

        let Some(parameter_index) = parameter_index else {
            recovered |= actual.is_recovered();

            let conversion = variadic_argument_conversion(request, actual.ty())?;

            let ordinal = super::super::capacity::selection_ordinal_u32(source_ordinal);

            on_argument(SelectedArgument::Explicit {
                expression: argument.expression(),
                parameter: None,
                ordinal,
                conversion,
                reborrow: None,
            });

            continue;
        };

        let expected = parameters[parameter_index].ty();

        let is_overload = mode == CallableSelectionMode::Overload;

        let conversion = match match_input(
            request,
            types,
            argument.expression(),
            expected,
            formed_views,
            is_overload,
            is_final,
        ) {
            InputMatch::Accepted(conversion) => conversion,
            InputMatch::Rejected(actual) => {
                let ordinal = super::super::capacity::selection_ordinal_u64(source_ordinal);

                return Ok(ArgumentMapping::Rejected(SelectionCallableArgumentRejection::Type {
                    name: argument.name().map(bray_diagnostics::DiagnosticName::of),
                    ordinal,
                    expected,
                    actual,
                }));
            }
            InputMatch::Unknown => {
                recovered = true;

                SelectedConversion::new(actual.ty(), expected, ConversionTarget::Identity)
            }
        };

        supplied[parameter_index] = Some(argument.expression());

        let parameter = signatures.map(|signatures| signatures[parameter_index].parameter());

        let Ok(ordinal) = u32::try_from(parameter_index) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in map_arguments"
            );
        };

        on_argument(SelectedArgument::Explicit {
            expression: argument.expression(),
            parameter,
            ordinal,
            conversion,
            // Nothing is lent when the argument never returns.
            reborrow: if is_never(request, actual) {
                None
            } else {
                parameter_borrows.map_or_else(
                    || match request.semantic_values().type_data(expected) {
                        TypeData::Borrow { kind, .. } => Some(*kind),
                        _ => None,
                    },
                    |borrows| borrows[parameter_index],
                )
            },
        });
    }

    let Some(signatures) = signatures else {
        if let Some(index) = supplied.iter().position(Option::is_none) {
            let ordinal = super::super::capacity::selection_ordinal_u64(index);

            return Ok(ArgumentMapping::Rejected(SelectionCallableArgumentRejection::Missing {
                name: bray_diagnostics::DiagnosticName::of(parameters[index].name()),
                ordinal,
                expected: parameters[index].ty(),
            }));
        }

        return Ok(ArgumentMapping::Mapped { recovered });
    };

    let mut seen_parameters = BTreeSet::new();

    for (index, signature) in signatures.iter().copied().enumerate() {
        if !seen_parameters.insert(signature.parameter()) {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in map_arguments"
            );
        }

        if supplied[index].is_some() {
            continue;
        }

        if mode == CallableSelectionMode::Overload {
            let ordinal = super::super::capacity::selection_ordinal_u64(index);

            return Ok(ArgumentMapping::Rejected(SelectionCallableArgumentRejection::Missing {
                name: bray_diagnostics::DiagnosticName::of(parameters[index].name()),
                ordinal,
                expected: parameters[index].ty(),
            }));
        }

        let Some((_, provider)) = defaults
            .iter()
            .find(|(parameter, _)| *parameter == signature.parameter())
            .copied()
        else {
            let ordinal = super::super::capacity::selection_ordinal_u64(index);

            return Ok(ArgumentMapping::Rejected(SelectionCallableArgumentRejection::Missing {
                name: bray_diagnostics::DiagnosticName::of(parameters[index].name()),
                ordinal,
                expected: parameters[index].ty(),
            }));
        };

        let Ok(ordinal) = u32::try_from(index) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in map_arguments"
            );
        };

        on_argument(SelectedArgument::Default {
            parameter: signature.parameter(),
            ordinal,
            provider,
            ty: parameters[index].ty(),
        });
    }

    Ok(ArgumentMapping::Mapped { recovered })
}

fn map_argument_parameter_indices_for_diagnostic(
    arguments: &[BoundArgument],
    parameters: &[bray_symbols::CallableParameterData],
    variadic: bool,
) -> Result<Vec<Option<usize>>, SelectionCallableArgumentRejection> {
    let mut supplied = vec![false; parameters.len()];
    let mut positional_index = 0;
    let mut saw_named = false;
    let mut mapped = Vec::with_capacity(arguments.len());

    for (source_ordinal, argument) in arguments.iter().enumerate() {
        let ordinal = super::super::capacity::selection_ordinal_u64(source_ordinal);

        let parameter_index = match argument.name() {
            Some(name) => {
                saw_named = true;

                let Some(index) = parameters
                    .iter()
                    .position(|parameter| parameter.name().as_str() == name.as_str())
                else {
                    return Err(SelectionCallableArgumentRejection::UnknownName {
                        provided: bray_diagnostics::DiagnosticName::of(name),
                        accepted: parameters
                            .iter()
                            .map(|parameter| bray_diagnostics::DiagnosticName::of(parameter.name()))
                            .collect(),
                    });
                };

                index
            }
            None if saw_named => {
                return Err(SelectionCallableArgumentRejection::PositionalAfterNamed { ordinal });
            }
            None => {
                let index = positional_index;

                positional_index += 1;

                let Some(parameter) = parameters.get(index) else {
                    if variadic {
                        mapped.push(None);
                        continue;
                    }

                    return Err(SelectionCallableArgumentRejection::PositionalUnavailable { ordinal });
                };

                if parameter.position() != CallablePosition::PositionalOrNamed {
                    return Err(SelectionCallableArgumentRejection::PositionalUnavailable { ordinal });
                }

                index
            }
        };

        if std::mem::replace(&mut supplied[parameter_index], true) {
            return Err(SelectionCallableArgumentRejection::Duplicate {
                name: argument.name().map(bray_diagnostics::DiagnosticName::of),
                ordinal,
            });
        }

        mapped.push(Some(parameter_index));
    }

    Ok(mapped)
}

pub(crate) fn map_argument_parameter_indices(
    arguments: &[BoundArgument],
    parameters: &[bray_symbols::CallableParameterData],
    variadic: bool,
) -> Option<Vec<Option<usize>>> {
    let mut supplied = vec![false; parameters.len()];
    let mut positional_index = 0;
    let mut saw_named = false;
    let mut mapped = Vec::with_capacity(arguments.len());

    for argument in arguments {
        let parameter_index = match argument.name() {
            Some(name) => {
                saw_named = true;

                parameters
                    .iter()
                    .position(|parameter| parameter.name().as_str() == name.as_str())
                    .map(Some)
            }
            None if saw_named => return None,
            None => {
                let index = positional_index;

                positional_index += 1;

                match parameters.get(index) {
                    Some(parameter) => {
                        (parameter.position() == CallablePosition::PositionalOrNamed).then_some(Some(index))
                    }
                    None if variadic => Some(None),
                    None => None,
                }
            }
        }?;

        if let Some(parameter_index) = parameter_index
            && std::mem::replace(&mut supplied[parameter_index], true)
        {
            return None;
        }

        mapped.push(parameter_index);
    }

    Some(mapped)
}

fn variadic_argument_conversion<C>(
    request: CheckerUnitView<'_, C>,
    source: bray_symbols::TypeId,
) -> CheckerQueryResult<SelectedConversion, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(target) = super::super::operation::c_variadic_promotion_target(request, source)? else {
        return Ok(SelectedConversion::new(source, source, ConversionTarget::Identity));
    };

    Ok(SelectedConversion::new(source, target, ConversionTarget::CVariadicPromotion))
}

pub(super) fn expression_type(
    types: &CheckedExpressionTypes,
    expression: bray_bound_tree::BoundExpressionId,
) -> ExpressionTypeResult {
    types
        .expression(expression)
        .unwrap_or_else(|| panic!("call selection requires a checked type for {expression:?}"))
}
