use bray_bound_tree::{CheckedExpressionTypes, SelectedCall};

use crate::unit::assert_unit_inputs;
use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

use super::super::{
    CallableCandidate, CallableCandidateState, CallableSelectionRequest, CandidateSelection,
    SelectionCandidateSignature, SelectionFailure, SelectionFailureCandidate, SelectionInaccessibility,
    SelectionRejectedCandidate,
};

use super::applicability::{
    CandidateApplicability, CandidateCheck, CandidateInput, check_candidate, check_candidate_applicability,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum CallableSelectionMode {
    Direct,
    Overload,
}

pub(in crate::selection) fn select<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    input: CallableSelectionRequest,
) -> Result<Option<CandidateSelection<SelectedCall>>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    select_candidates(request, types, &input, &input.candidates)
}

pub(in crate::selection) fn select_candidates<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    input: &CallableSelectionRequest,
    candidates: &[CallableCandidate],
) -> Result<Option<CandidateSelection<SelectedCall>>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    if request.is_cancelled() {
        return Ok(None);
    }

    assert_unit_inputs(request, [("expression types", (types.unit(), types.kind()))]);

    let mode = callable_selection_mode(request, input);

    if candidates.windows(2).any(|pair| pair[0].key() >= pair[1].key()) {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in select_candidates: expression {:?}, candidate keys {:?}",
            input.expression(),
            candidates.iter().map(CallableCandidate::key).collect::<Vec<_>>()
        );
    }

    let mut applicable = Vec::new();
    let mut inaccessible = Vec::new();
    let mut rejected = Vec::new();
    let mut has_recovered = false;

    let candidate_input = CandidateInput {
        types,
        mode,
        callee_member: input.callee_member(),
        receiver: input.receiver,
        generic_arguments: &input.generic_arguments,
        arguments: &input.arguments,
    };

    for candidate in candidates {
        if request.is_cancelled() {
            return Ok(None);
        }

        let state = candidate.state();

        match state {
            CallableCandidateState::Unavailable => continue,
            CallableCandidateState::Inaccessible | CallableCandidateState::Available => {}
            CallableCandidateState::Recovered => {
                has_recovered = true;
                continue;
            }
        }

        if state == CallableCandidateState::Inaccessible {
            match check_candidate_applicability(
                request,
                candidate_input,
                candidate,
                &mut |_| {},
                &mut |_| {},
                &mut |_| {},
            ) {
                CandidateApplicability::Applicable { .. } => {
                    inaccessible.push(failure_candidate(candidate));
                }
                CandidateApplicability::Incompatible(reason) => {
                    rejected.push(SelectionRejectedCandidate::new(failure_candidate(candidate), reason))
                }
                CandidateApplicability::Recovered => has_recovered = true,
            }

            continue;
        }

        let diagnostic_candidate = failure_candidate(candidate);

        let Some(candidate) = check_candidate(request, candidate_input, candidate)? else {
            return Ok(None);
        };

        match candidate {
            CandidateCheck::Applicable { key, call } => {
                applicable.push((diagnostic_candidate, key, call));
            }
            CandidateCheck::Incompatible(reason) => {
                rejected.push(SelectionRejectedCandidate::new(diagnostic_candidate, reason))
            }
            CandidateCheck::Recovered => has_recovered = true,
        }
    }

    match applicable.len() {
        1 => Ok(Some(CandidateSelection::Selected(applicable.remove(0).2))),
        count if count > 1 => Ok(Some(CandidateSelection::Failed(SelectionFailure::Ambiguous(
            applicable.into_iter().map(|(candidate, _, _)| candidate).collect(),
        )))),
        _ if !inaccessible.is_empty() => Ok(Some(CandidateSelection::Failed(SelectionFailure::Inaccessible {
            candidates: inaccessible.into(),
            reason: SelectionInaccessibility::NotVisibleFromRequestingContext,
        }))),
        _ if has_recovered => Ok(Some(CandidateSelection::Failed(SelectionFailure::Recovered))),
        _ if !rejected.is_empty() => Ok(Some(CandidateSelection::Failed(SelectionFailure::Incompatible(
            rejected.into(),
        )))),
        _ => Ok(Some(CandidateSelection::Failed(SelectionFailure::Unavailable))),
    }
}

fn failure_candidate(candidate: &CallableCandidate) -> SelectionFailureCandidate {
    SelectionFailureCandidate::new(
        candidate.key().clone(),
        SelectionCandidateSignature::Callable {
            callable_type: candidate.callable_type(),
            result_type: candidate.result(),
        },
    )
}

pub(crate) fn viable_candidate_indices<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    input: &CallableSelectionRequest,
    candidates: &[CallableCandidate],
) -> Option<Vec<usize>>
where
    C: CheckerRequestContext + ?Sized,
{
    if request.is_cancelled() {
        return None;
    }

    assert_unit_inputs(request, [("expression types", (types.unit(), types.kind()))]);

    let mode = callable_selection_mode(request, input);
    let mut viable = Vec::new();

    let candidate_input = CandidateInput {
        types,
        mode,
        callee_member: input.callee_member(),
        receiver: input.receiver,
        generic_arguments: &input.generic_arguments,
        arguments: &input.arguments,
    };

    for (index, candidate) in candidates.iter().enumerate() {
        if request.is_cancelled() {
            return None;
        }

        if !matches!(
            candidate.state(),
            CallableCandidateState::Available | CallableCandidateState::Inaccessible
        ) {
            continue;
        }

        match check_candidate_applicability(request, candidate_input, candidate, &mut |_| {}, &mut |_| {}, &mut |_| {})
        {
            CandidateApplicability::Applicable { .. } | CandidateApplicability::Recovered => {
                viable.push(index);
            }
            CandidateApplicability::Incompatible(_) => {}
        }
    }

    Some(viable)
}

fn callable_selection_mode<C>(
    request: CheckerUnitView<'_, C>,
    input: &CallableSelectionRequest,
) -> CallableSelectionMode
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(bray_bound_tree::BoundExpression::Call(call)) = request.view().expression(input.expression()) else {
        panic!("callable selection {:?} must name a committed call", input.expression());
    };

    let callee = request
        .view()
        .expression(call.callee())
        .expect("committed call must have a callee");

    let is_overload = match callee {
        bray_bound_tree::BoundExpression::MemberAccess(member) => {
            member_selection_is_overload(input, member.receiver())
        }
        bray_bound_tree::BoundExpression::TraitQualifiedMember(member) => {
            member_selection_is_overload(input, member.receiver())
        }
        _ => {
            assert!(
                input.callee_member().is_none() && input.receiver().is_none(),
                "non-member call {:?} cannot carry a member receiver",
                input.expression()
            );

            matches!(callee, bray_bound_tree::BoundExpression::Name(name) if matches!(name.target(), bray_bound_tree::BoundReferenceTarget::Surface(symbol) if symbol.kind() == bray_symbols::SymbolKind::CallableOverload))
        }
    };

    if is_overload {
        CallableSelectionMode::Overload
    } else {
        CallableSelectionMode::Direct
    }
}

fn member_selection_is_overload(
    input: &CallableSelectionRequest,
    receiver: bray_bound_tree::BoundExpressionId,
) -> bool {
    let Some(member) = input.callee_member() else {
        assert!(
            input.receiver().is_none(),
            "unselected member call {:?} cannot carry a receiver",
            input.expression()
        );

        return false;
    };

    // A type qualifier supplies no runtime receiver. Applicability checks whether one is required.
    if let Some(actual) = input.receiver() {
        assert_eq!(
            Some(actual.expression()),
            member.is_callable_declaration().then_some(receiver),
            "member call {:?} must preserve its declaration receiver or stored callable value",
            input.expression()
        );
    }

    member.member().kind() == bray_symbols::SymbolKind::CallableOverload
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{
        BoundArgument, BoundCallExpression, BoundCallResult, BoundCallableTarget, BoundExpression, BoundExpressionId,
        BoundGenericArgument, BoundMemberAccessExpression, BoundMemberSelector, BoundResolvedCall, BoundUnit,
        BoundUnitId, CheckedExpressionTypes, ConversionTarget, ExpressionTypeResult, ExpressionTypeStatus,
        MemberTarget, SelectedArgument, SelectedCall, SelectedConversion,
    };
    use bray_symbols::{
        CallableAbi, CallableConstness, CallableDefinitionId, CallableDependencyContracts, CallableInstanceData,
        CallableParameterData, CallableParameterDefaultProviderSymbolId, CallableParameterMode, CallableParameterName,
        CallableParameterSignature, CallableParameterSymbolId, CallablePosition, CallableSignature, CallableTrust,
        CallableTypeData, DependencyContractTemplateData, FunctionSymbolId, GenericArgument, GenericOwnerId,
        GenericParameterSymbolId, GenericSubstitutionData, GenericTypeParameterSymbolId, ReceiverMode,
        ReceiverParameterSignature, ReceiverParameterSymbolId, SymbolId, SymbolKind, TypeData, TypeId,
    };

    use crate::test_support::{
        TestCheckerContext, callable_entry, checked_expression_types, declaration_key, expression_unit, nullable_type,
        push_expression, semantic_values, symbol_name, tuple_type,
    };
    use crate::{
        CallableCandidate, CallableCandidateState, CallableSelectionRequest, CandidateSelection, CheckerUnitView,
        DefaultSemanticSelector, ReceiverCapability, ReceiverSelection, SelectionFailure, SemanticSelector,
    };

    #[test]
    fn direct_calls_map_named_arguments_before_declaration_order_defaults() {
        let fixture = call_fixture(BoundUnitId::new(70), true);
        let candidate = callable_candidate(1, fixture.value_type, true);

        let input = named_request(&fixture, [candidate]);
        let result = select(&fixture.unit, &fixture.types, input);

        assert!(result.diagnostics().is_empty());

        let CandidateSelection::Selected(call) = result.value() else {
            panic!("one direct callable must be selected");
        };

        assert_eq!(call.abi(), CallableAbi::C);

        assert_eq!(
            call.arguments(),
            [
                SelectedArgument::Explicit {
                    expression: fixture.argument,
                    parameter: Some(parameter(2)),
                    ordinal: 1,
                    reborrow: None,
                    conversion: SelectedConversion::new(
                        fixture.value_type,
                        fixture.value_type,
                        ConversionTarget::Identity,
                    ),
                },
                SelectedArgument::Default {
                    parameter: parameter(1),
                    ordinal: 0,
                    provider: default_provider(1),
                    ty: fixture.value_type,
                },
            ]
        );
    }

    #[test]
    fn direct_calls_initialize_nullable_parameters_from_present_values() {
        let fixture = call_fixture(BoundUnitId::new(91), true);
        let nullable = nullable_type(fixture.value_type);

        let candidate =
            callable_candidate_with_types(1, nullable, fixture.value_type, true, CallableCandidateState::Available);

        let input = named_request(&fixture, [candidate]);
        let result = select(&fixture.unit, &fixture.types, input);

        let CandidateSelection::Selected(call) = result.value() else {
            panic!("call with a present nullable argument must be selected");
        };

        assert!(matches!(
            call.arguments(),
            [
                SelectedArgument::Explicit {
                    conversion,
                    ordinal: 1,
                    ..
                },
                SelectedArgument::Default { ordinal: 0, .. },
            ] if conversion == &SelectedConversion::new(
                fixture.value_type,
                nullable,
                ConversionTarget::NullablePresent,
            )
        ));
    }

    #[test]
    fn overload_selection_does_not_use_omitted_parameter_defaults() {
        let fixture = overload_call_fixture(BoundUnitId::new(71), true);
        let candidate = callable_candidate(1, fixture.value_type, true);

        let input = named_request(&fixture, [candidate]);
        let result = select(&fixture.unit, &fixture.types, input);

        assert!(matches!(
            result.value(),
            CandidateSelection::Failed(SelectionFailure::Incompatible(_))
        ));
    }

    #[test]
    fn overload_selection_does_not_use_candidate_result_types() {
        let fixture = call_fixture(BoundUnitId::new(77), true);
        let other_result = tuple_type([fixture.value_type]);

        let first = callable_candidate_with_types(
            1,
            fixture.value_type,
            fixture.value_type,
            true,
            CallableCandidateState::Available,
        );

        let second =
            callable_candidate_with_types(2, fixture.value_type, other_result, true, CallableCandidateState::Available);

        let input = named_request(&fixture, [first, second]);
        let result = select(&fixture.unit, &fixture.types, input);

        assert!(matches!(
            result.value(),
            CandidateSelection::Failed(SelectionFailure::Ambiguous(_))
        ));
    }

    #[test]
    fn positional_arguments_require_positional_parameter_permission() {
        let fixture = call_fixture(BoundUnitId::new(72), false);
        let candidate = callable_candidate(1, fixture.value_type, false);

        let input = CallableSelectionRequest::new(
            fixture.call,
            None,
            None,
            [],
            [BoundArgument::new(fixture.argument, None, false)],
            [candidate],
        );

        let result = select(&fixture.unit, &fixture.types, input);

        assert!(matches!(
            result.value(),
            CandidateSelection::Failed(SelectionFailure::Incompatible(_))
        ));
    }

    #[test]
    fn generic_argument_arity_accepts_omitted_inferred_arguments() {
        let fixture = call_fixture(BoundUnitId::new(79), false);
        let generic_argument = BoundGenericArgument::new(fixture.unit.key().source().syntax());

        let target = BoundCallableTarget::Declaration(generic_callable_instance(5, fixture.value_type));

        let context = TestCheckerContext::new(false);
        let entry = callable_entry(fixture.unit.key());

        let request = CheckerUnitView::new(&fixture.unit, &entry, &context);

        assert!(matches!(
            crate::selection::call::applicability::generic_arguments_are_compatible(
                request,
                &[generic_argument],
                target
            ),
            crate::selection::call::applicability::Compatibility::Yes
        ));

        assert!(matches!(
            crate::selection::call::applicability::generic_arguments_are_compatible(request, &[], target),
            crate::selection::call::applicability::Compatibility::Yes
        ));
    }

    #[test]
    #[should_panic(expected = "must preserve its declaration receiver or stored callable value")]
    fn method_requests_require_the_bound_callee_receiver() {
        let fixture = method_call_fixture(BoundUnitId::new(78));
        let context = TestCheckerContext::new(false);
        let entry = callable_entry(fixture.unit.key());

        let request = CheckerUnitView::new(&fixture.unit, &entry, &context);

        let member = FunctionSymbolId::from_symbol_id(SymbolId::new(4));

        let input = CallableSelectionRequest::new(
            fixture.call,
            Some(MemberTarget::new(member.into(), fixture.value_type, [])),
            Some(ReceiverSelection::new(fixture.unrelated_receiver, ReceiverCapability::Shared)),
            [],
            [],
            [],
        );

        let _ = super::select(request, &fixture.types, input);
    }

    #[test]
    fn method_selection_retains_the_checked_receiver_mapping() {
        let fixture = method_call_fixture(BoundUnitId::new(80));
        let member = FunctionSymbolId::from_symbol_id(SymbolId::new(4));

        let input = CallableSelectionRequest::new(
            fixture.call,
            Some(MemberTarget::new(member.into(), fixture.value_type, [])),
            Some(ReceiverSelection::new(fixture.receiver, ReceiverCapability::Shared)),
            [],
            [],
            [method_candidate(1, fixture.value_type)],
        );

        let result = select(&fixture.unit, &fixture.types, input);

        let CandidateSelection::Selected(call) = result.value() else {
            panic!("applicable method must be selected");
        };

        let Some(receiver) = call.receiver() else {
            panic!("method selection must retain its receiver");
        };

        assert_eq!(receiver.expression(), fixture.receiver);
        assert_eq!(receiver.parameter(), receiver_parameter());

        assert_eq!(receiver.source_type(), fixture.value_type);
        assert_eq!(receiver.target_type(), fixture.value_type);
    }

    #[test]
    fn inaccessible_candidates_are_reported_only_when_otherwise_applicable() {
        let fixture = call_fixture(BoundUnitId::new(73), true);

        let applicable =
            callable_candidate_with_state(1, fixture.value_type, true, CallableCandidateState::Inaccessible);

        let input = named_request(&fixture, [applicable]);
        let result = select(&fixture.unit, &fixture.types, input);

        assert!(matches!(
            result.value(),
            CandidateSelection::Failed(SelectionFailure::Inaccessible { .. })
        ));

        let incompatible_type = tuple_type([fixture.value_type]);

        let incompatible = callable_candidate_with_types(
            2,
            incompatible_type,
            fixture.value_type,
            true,
            CallableCandidateState::Inaccessible,
        );

        let input = named_request(&fixture, [incompatible]);
        let result = select(&fixture.unit, &fixture.types, input);

        assert!(matches!(
            result.value(),
            CandidateSelection::Failed(SelectionFailure::Incompatible(_))
        ));
    }

    #[test]
    fn unavailable_candidates_do_not_participate() {
        let fixture = call_fixture(BoundUnitId::new(74), true);

        let candidate = callable_candidate_with_state(1, fixture.value_type, true, CallableCandidateState::Unavailable);

        let input = named_request(&fixture, [candidate]);
        let result = select(&fixture.unit, &fixture.types, input);

        assert!(matches!(
            result.value(),
            CandidateSelection::Failed(SelectionFailure::Unavailable)
        ));
    }

    #[test]
    fn recovered_candidates_preserve_recovery() {
        let fixture = call_fixture(BoundUnitId::new(75), true);

        let candidate = callable_candidate_with_state(1, fixture.value_type, true, CallableCandidateState::Recovered);

        let input = named_request(&fixture, [candidate]);
        let result = select(&fixture.unit, &fixture.types, input);

        assert!(matches!(
            result.value(),
            CandidateSelection::Failed(SelectionFailure::Recovered)
        ));

        assert!(result.diagnostics().is_empty());
    }

    #[test]
    fn cancellation_publishes_no_selection_or_diagnostics() {
        let fixture = call_fixture(BoundUnitId::new(76), true);
        let candidate = callable_candidate(1, fixture.value_type, true);
        let input = named_request(&fixture, [candidate]);
        let context = TestCheckerContext::new(true);

        let outcome = select_outcome(&fixture.unit, &fixture.types, input, &context);

        assert_eq!(outcome, crate::CheckerOutcome::Cancelled);
    }

    struct CallFixture {
        unit: BoundUnit,
        types: CheckedExpressionTypes,
        call: BoundExpressionId,
        argument: BoundExpressionId,
        value_type: TypeId,
    }

    struct MethodCallFixture {
        unit: BoundUnit,
        types: CheckedExpressionTypes,
        call: BoundExpressionId,
        receiver: BoundExpressionId,
        unrelated_receiver: BoundExpressionId,
        value_type: TypeId,
    }

    fn named_request(
        fixture: &CallFixture,
        candidates: impl IntoIterator<Item = CallableCandidate>,
    ) -> CallableSelectionRequest {
        CallableSelectionRequest::new(
            fixture.call,
            None,
            None,
            [],
            [BoundArgument::new(
                fixture.argument,
                Some(symbol_name("second")),
                false,
            )],
            candidates,
        )
    }

    fn call_fixture(unit: BoundUnitId, named_argument: bool) -> CallFixture {
        call_fixture_with_kind(unit, named_argument, SymbolKind::Function)
    }

    fn overload_call_fixture(unit: BoundUnitId, named_argument: bool) -> CallFixture {
        call_fixture_with_kind(unit, named_argument, SymbolKind::CallableOverload)
    }

    fn call_fixture_with_kind(unit: BoundUnitId, named_argument: bool, callee_kind: SymbolKind) -> CallFixture {
        let value_type = tuple_type([]);

        let (unit, expressions) = expression_unit(unit, |tree, origin| {
            let callee = push_expression(tree, callable_name_expression(origin, callee_kind));

            let argument =
                push_expression(tree, crate::test_support::integer_literal_expression(origin, Some(value_type)));

            let name = named_argument.then(|| symbol_name("second"));

            let call = push_expression(
                tree,
                BoundExpression::Call(BoundCallExpression::pending(
                    origin,
                    callee,
                    [],
                    [BoundArgument::new(argument, name, false)],
                )),
            );

            vec![callee, argument, call]
        });

        let result = ExpressionTypeResult::new(value_type, ExpressionTypeStatus::Valid);
        let types = checked_expression_types(&unit, expressions.iter().copied(), result);

        CallFixture {
            call: expressions[2],
            argument: expressions[1],
            unit,
            types,
            value_type,
        }
    }

    fn method_call_fixture(unit: BoundUnitId) -> MethodCallFixture {
        let value_type = tuple_type([]);

        let (unit, expressions) = expression_unit(unit, |tree, origin| {
            let receiver =
                push_expression(tree, crate::test_support::integer_literal_expression(origin, Some(value_type)));

            let unrelated_receiver =
                push_expression(tree, crate::test_support::integer_literal_expression(origin, Some(value_type)));

            let callee = push_expression(
                tree,
                BoundExpression::MemberAccess(BoundMemberAccessExpression::new(
                    origin,
                    receiver,
                    Some(BoundMemberSelector::Name(symbol_name("method"))),
                    None,
                    false,
                    bray_symbols::NameAccess::Local,
                )),
            );

            let call = push_expression(
                tree,
                BoundExpression::Call(BoundCallExpression::pending(origin, callee, [], [])),
            );

            vec![receiver, unrelated_receiver, callee, call]
        });

        let result = ExpressionTypeResult::new(value_type, ExpressionTypeStatus::Valid);
        let types = checked_expression_types(&unit, expressions.iter().copied(), result);

        MethodCallFixture {
            call: expressions[3],
            receiver: expressions[0],
            unrelated_receiver: expressions[1],
            unit,
            types,
            value_type,
        }
    }

    fn callable_name_expression(origin: bray_bound_tree::BoundNodeOrigin, kind: SymbolKind) -> BoundExpression {
        let target = match kind {
            SymbolKind::CallableOverload => {
                bray_symbols::CallableOverloadSymbolId::from_symbol_id(SymbolId::new(0)).into()
            }
            _ => FunctionSymbolId::from_symbol_id(SymbolId::new(0)).into(),
        };

        BoundExpression::Name(bray_bound_tree::BoundNameExpression::new(
            origin,
            bray_bound_tree::BoundReferenceTarget::Surface(target),
            None,
            false,
            bray_symbols::NameAccess::Local,
        ))
    }

    fn callable_candidate(declaration: u32, value_type: TypeId, two_parameters: bool) -> CallableCandidate {
        callable_candidate_with_state(declaration, value_type, two_parameters, CallableCandidateState::Available)
    }

    fn method_candidate(declaration: u32, value_type: TypeId) -> CallableCandidate {
        let dependency = semantic_values()
            .intern_dependency_contract_template(DependencyContractTemplateData::new([]))
            .unwrap_or_else(|error| panic!("empty dependency contract must intern: {error:?}"));

        let callable_type = semantic_values()
            .intern_type(TypeData::Callable(CallableTypeData::new(
                [],
                value_type,
                CallableConstness::Runtime,
                CallableTrust::Safe,
                CallableAbi::Bray,
                CallableDependencyContracts::synchronous(dependency),
            )))
            .unwrap_or_else(|error| panic!("method callable type must intern: {error:?}"));

        let signature = CallableSignature::new(
            callable_type,
            Some(ReceiverParameterSignature::new(
                receiver_parameter(),
                value_type,
                ReceiverMode::Shared,
            )),
            [],
            value_type,
        );

        let resolution = BoundResolvedCall::new(
            BoundCallableTarget::Indirect(callable_type),
            [],
            BoundCallResult::Immediate(value_type),
        );

        CallableCandidate::new(
            declaration_key(SymbolKind::Function, declaration),
            resolution,
            signature,
            [],
            CallableCandidateState::Available,
        )
    }

    fn callable_candidate_with_state(
        declaration: u32,
        value_type: TypeId,
        two_parameters: bool,
        state: CallableCandidateState,
    ) -> CallableCandidate {
        callable_candidate_with_types(declaration, value_type, value_type, two_parameters, state)
    }

    fn callable_candidate_with_types(
        declaration: u32,
        parameter_type: TypeId,
        result_type: TypeId,
        two_parameters: bool,
        state: CallableCandidateState,
    ) -> CallableCandidate {
        let parameters = if two_parameters {
            vec![
                parameter_data("first", CallablePosition::NamedOnly, parameter_type),
                parameter_data("second", CallablePosition::NamedOnly, parameter_type),
            ]
        } else {
            vec![parameter_data(
                "first",
                CallablePosition::NamedOnly,
                parameter_type,
            )]
        };

        let dependency =
            match semantic_values().intern_dependency_contract_template(DependencyContractTemplateData::new([])) {
                Ok(dependency) => dependency,
                Err(error) => panic!("empty dependency contract must be valid: {error:?}"),
            };

        let callable_type = CallableTypeData::new(
            parameters,
            result_type,
            CallableConstness::Runtime,
            CallableTrust::Safe,
            CallableAbi::C,
            CallableDependencyContracts::synchronous(dependency),
        );

        let callable_type = match semantic_values().intern_type(TypeData::Callable(callable_type)) {
            Ok(callable_type) => callable_type,
            Err(error) => panic!("callable test type must be valid: {error:?}"),
        };

        let signatures = if two_parameters {
            vec![
                CallableParameterSignature::new(parameter(1), parameter_type),
                CallableParameterSignature::new(parameter(2), parameter_type),
            ]
        } else {
            vec![CallableParameterSignature::new(
                parameter(1),
                parameter_type,
            )]
        };

        let signature = CallableSignature::new(callable_type, None, signatures, result_type);

        let defaults = two_parameters.then_some((parameter(1), default_provider(1))).into_iter();

        let resolution = BoundResolvedCall::new(
            BoundCallableTarget::Indirect(callable_type),
            [],
            BoundCallResult::Immediate(result_type),
        );

        CallableCandidate::new(
            declaration_key(SymbolKind::Function, declaration),
            resolution,
            signature,
            defaults,
            state,
        )
    }

    fn parameter_data(name: &str, position: CallablePosition, ty: TypeId) -> CallableParameterData {
        let Some(name) = CallableParameterName::try_new(name) else {
            panic!("test parameter name must be valid");
        };

        CallableParameterData::new(name, position, CallableParameterMode::Immutable, ty)
    }

    fn receiver_parameter() -> ReceiverParameterSymbolId {
        ReceiverParameterSymbolId::from_symbol_id(SymbolId::new(3))
    }

    fn select(
        unit: &BoundUnit,
        types: &CheckedExpressionTypes,
        input: CallableSelectionRequest,
    ) -> bray_diagnostics::DiagnosticResult<CandidateSelection<SelectedCall>> {
        let context = TestCheckerContext::new(false);

        match select_outcome(unit, types, input, &context) {
            crate::CheckerOutcome::Complete(result) => result,
            other => panic!("call selection must complete: {other:?}"),
        }
    }

    fn select_outcome<'unit>(
        unit: &'unit BoundUnit,
        types: &CheckedExpressionTypes,
        input: CallableSelectionRequest,
        context: &'unit TestCheckerContext,
    ) -> crate::CheckerOutcome<CandidateSelection<SelectedCall>> {
        let entry = callable_entry(unit.key());

        let request = CheckerUnitView::new(unit, &entry, context);

        DefaultSemanticSelector.select_callable(request, types, input)
    }

    fn parameter(index: u32) -> CallableParameterSymbolId {
        CallableParameterSymbolId::from_symbol_id(SymbolId::new(index))
    }

    fn generic_callable_instance(declaration: u32, argument: TypeId) -> CallableInstanceData {
        let function = FunctionSymbolId::from_symbol_id(SymbolId::new(declaration));

        let Some(owner) = GenericOwnerId::try_new(function.into()) else {
            panic!("function must support generic substitutions");
        };

        let parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(100));

        let substitution = GenericSubstitutionData::try_new(
            owner,
            [GenericParameterSymbolId::from(parameter)],
            [GenericArgument::Type(argument)],
        );

        let substitution = match substitution {
            Ok(substitution) => substitution,
            Err(error) => panic!("generic callable substitution must validate: {error:?}"),
        };

        let substitution = match semantic_values().intern_generic_substitution(substitution) {
            Ok(substitution) => substitution,
            Err(error) => panic!("generic callable substitution must be interned: {error:?}"),
        };

        let Some(definition) = CallableDefinitionId::try_new(function.into()) else {
            panic!("function must be a callable definition");
        };

        CallableInstanceData::new(definition, substitution)
    }

    fn default_provider(index: u32) -> CallableParameterDefaultProviderSymbolId {
        CallableParameterDefaultProviderSymbolId::from_symbol_id(SymbolId::new(10 + index))
    }
}
