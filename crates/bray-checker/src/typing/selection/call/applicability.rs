use std::collections::BTreeSet;

use bray_bound_tree::{
    BoundArgument, BoundCallableTarget, BoundExpression, BoundExpressionId, BoundGenericArgument, BoundMemberSelector,
    CheckedExpressionTypes, SelectedArgument, SelectedCall, SelectedImplementationWitness, SelectedReceiver,
};
use bray_symbols::{
    BorrowKind, CallableAbi, CallableParameterDefaultProviderSymbolId, CallableParameterSymbolId, CallableSignature,
    CallableTypeData, ImplementationSelection, ReceiverMode, TypeData, TypeId,
};

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

use super::super::{
    CallableCandidate, ImplementationSelectionEvidence, ReceiverCapability, SelectionCandidateKey,
    SelectionCandidateRejectionReason,
};

use super::arguments::{ArgumentMapping, expression_type, map_arguments};
use super::select::CallableSelectionMode;

#[expect(
    clippy::large_enum_variant,
    reason = "keeping the selected call inline avoids allocation in candidate selection"
)]
pub(super) enum CandidateCheck {
    Applicable {
        key: SelectionCandidateKey,
        call: SelectedCall,
    },
    Incompatible(SelectionCandidateRejectionReason),
    Recovered,
}

#[derive(Clone, Copy)]
pub(super) struct CandidateInput<'input> {
    pub(super) types: &'input CheckedExpressionTypes,
    pub(super) mode: CallableSelectionMode,
    pub(super) callee_member: Option<&'input bray_bound_tree::MemberTarget>,
    pub(super) receiver: Option<super::super::ReceiverSelection>,
    pub(super) generic_arguments: &'input [BoundGenericArgument],
    pub(super) arguments: &'input [BoundArgument],
    /// The values that can become the trait view that a parameter names, each with that view.
    pub(super) formed_views: &'input BTreeSet<(BoundExpressionId, TypeId)>,
    /// Whether an argument that has no type by now never gets one.
    pub(super) is_final: bool,
}

pub(super) fn check_candidate<C>(
    request: CheckerUnitView<'_, C>,
    input: CandidateInput<'_>,
    candidate: &CallableCandidate,
) -> Result<Option<CandidateCheck>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut selected_arguments = Vec::new();
    let mut witnesses = Vec::new();
    let mut selected_receiver = None;

    match check_candidate_applicability(
        request,
        input,
        candidate,
        &mut |receiver| selected_receiver = receiver,
        &mut |argument| selected_arguments.push(argument),
        &mut |witness| witnesses.push(witness),
    ) {
        CandidateApplicability::Applicable { abi, constness, phase_behaviors } => {
            // The durable selection owns Arc-backed candidate data after the probe ends.
            let key = candidate.key().clone();
            let resolution = candidate.resolution().clone();

            let implementation_symbol = match resolution.target() {
                BoundCallableTarget::Declaration(instance)
                | BoundCallableTarget::TraitView { member: instance, .. } => Some(instance.definition().symbol()),
                BoundCallableTarget::Predicate(instance) => Some(instance.definition().into_any()),
                BoundCallableTarget::Indirect(_) => input.callee_member.map(|member| member.member()),
                BoundCallableTarget::Anonymous(_) => None,
            };

            let implementation_hook = match implementation_symbol {
                Some(symbol) => match request.implementation_hook(symbol) {
                    Ok(Some(resolution)) if resolution.is_available() => Some(resolution.hook()),
                    Ok(_) => None,
                    Err(CheckerQueryError::Cancelled) => return Ok(None),
                    Err(CheckerQueryError::Upstream(error)) => {
                        return Err(CheckerQueryError::Upstream(error));
                    }
                },
                None => None,
            };

            Ok(Some(CandidateCheck::Applicable {
                key,
                call: SelectedCall::new(
                    resolution,
                    candidate.callable_type(),
                    constness,
                    abi,
                    phase_behaviors,
                    selected_receiver,
                    selected_arguments,
                    witnesses,
                )
                .with_member_dispatch(input.callee_member)
                .with_invocation(candidate.declaration_signature().map_or_else(
                    || bray_symbols::CallableInvocation::for_abi(abi),
                    bray_symbols::CallableSignature::invocation,
                ))
                .with_contract(candidate.contract().cloned())
                .with_implementation_hook(implementation_hook),
            }))
        }
        CandidateApplicability::Incompatible(reason) => Ok(Some(CandidateCheck::Incompatible(reason))),
        CandidateApplicability::Recovered => Ok(Some(CandidateCheck::Recovered)),
    }
}

pub(super) enum CandidateApplicability {
    Applicable {
        abi: CallableAbi,
        constness: bray_symbols::CallableConstness,
        phase_behaviors: bray_symbols::CallablePhaseBehaviors,
    },
    Incompatible(SelectionCandidateRejectionReason),
    Recovered,
}

pub(super) fn check_candidate_applicability<C>(
    request: CheckerUnitView<'_, C>,
    input: CandidateInput<'_>,
    candidate: &CallableCandidate,
    on_receiver: &mut impl FnMut(Option<SelectedReceiver>),
    on_argument: &mut impl FnMut(SelectedArgument),
    on_witness: &mut impl FnMut(SelectedImplementationWitness),
) -> CandidateApplicability
where
    C: CheckerRequestContext + ?Sized,
{
    // A whole item of a `with(...)` clause that states a type condition is no call that a unit checks.
    if let BoundCallableTarget::Predicate(predicate) = candidate.resolution().target()
        && request
            .context()
            .available_compiler_known_symbols()
            .symbol_implementation(predicate.definition().into_any())
            .and_then(bray_symbols::TypeCondition::of_implementation)
            .is_some()
    {
        return CandidateApplicability::Incompatible(SelectionCandidateRejectionReason::TypeConditionOutsideWith);
    }

    if matches!(candidate.resolution().target(), BoundCallableTarget::Predicate(_))
        && !matches!(
            request.semantic_context(),
            crate::SemanticUnitContext::PredicateDefinition(_)
                | crate::SemanticUnitContext::Constraint(_)
                | crate::SemanticUnitContext::ContractClause(_)
                | crate::SemanticUnitContext::TargetGate(_)
        )
    {
        return CandidateApplicability::Incompatible(SelectionCandidateRejectionReason::PredicateOutsideContract);
    }

    let callable_type = callable_type(request, candidate.callable_type());

    let TypeData::Callable(callable_type) = callable_type else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in check_candidate_applicability"
        );
    };

    if !callable_surface_is_consistent(
        candidate.resolution(),
        candidate.declaration_signature(),
        candidate.result(),
        callable_type,
        candidate.defaults(),
    ) {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in check_candidate_applicability"
        );
    }

    if let BoundCallableTarget::Declaration(callable) | BoundCallableTarget::TraitView { member: callable, .. } =
        candidate.resolution().target()
    {
        request
            .semantic_values()
            .intern_callable_instance(callable).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in check_candidate_applicability: {error:?}"));
    }

    match generic_arguments_are_compatible(request, input.generic_arguments, candidate.resolution().target()) {
        Compatibility::No(reason) => {
            return CandidateApplicability::Incompatible(reason);
        }
        Compatibility::Recovered => return CandidateApplicability::Recovered,
        Compatibility::Yes => {}
    }

    match select_receiver(
        request,
        input.types,
        input.receiver,
        input
            .callee_member
            .and_then(bray_bound_tree::MemberTarget::receiver)
            .or_else(|| candidate.declaration_signature().and_then(CallableSignature::receiver)),
    ) {
        ReceiverApplicability::Incompatible(reason) => {
            return CandidateApplicability::Incompatible(reason);
        }
        ReceiverApplicability::Recovered => return CandidateApplicability::Recovered,
        ReceiverApplicability::Applicable(receiver) => on_receiver(receiver),
    }

    let recovered = match map_arguments(request, input, callable_type, candidate, on_argument) {
        ArgumentMapping::Mapped { recovered } => recovered,
        ArgumentMapping::Rejected(reason) => {
            return CandidateApplicability::Incompatible(SelectionCandidateRejectionReason::CallableArgument(reason));
        }
    };

    if recovered {
        return CandidateApplicability::Recovered;
    }

    let Some(()) = visit_selected_witnesses(candidate.resolution(), candidate.implementation_selections(), on_witness)
    else {
        return CandidateApplicability::Incompatible(SelectionCandidateRejectionReason::RequiredImplementation);
    };

    CandidateApplicability::Applicable {
        abi: callable_type.abi(),
        constness: callable_type.constness(),
        phase_behaviors: callable_type.phase_behaviors().clone(),
    }
}

#[derive(Clone)]
pub(super) enum Compatibility {
    Yes,
    No(SelectionCandidateRejectionReason),
    Recovered,
}

pub(super) fn generic_arguments_are_compatible<C>(
    request: CheckerUnitView<'_, C>,
    arguments: &[BoundGenericArgument],
    target: BoundCallableTarget,
) -> Compatibility
where
    C: CheckerRequestContext + ?Sized,
{
    if arguments.iter().any(|argument| argument.is_recovered()) {
        return Compatibility::Recovered;
    }

    let expected_count = match target {
        BoundCallableTarget::Declaration(callable) | BoundCallableTarget::TraitView { member: callable, .. } => request
            .semantic_values()
            .generic_substitution_data(callable.substitution())
            .bindings()
            .len(),
        BoundCallableTarget::Predicate(predicate) => request
            .semantic_values()
            .generic_substitution_data(predicate.substitution())
            .bindings()
            .len(),
        BoundCallableTarget::Anonymous(_) | BoundCallableTarget::Indirect(_) => 0,
    };

    if arguments.len() <= expected_count {
        Compatibility::Yes
    } else {
        let provided = super::super::capacity::selection_ordinal_u64(arguments.len());

        let maximum = super::super::capacity::selection_ordinal_u64(expected_count);

        Compatibility::No(SelectionCandidateRejectionReason::GenericArgumentCount { provided, maximum })
    }
}

fn callable_surface_is_consistent(
    resolution: &bray_bound_tree::BoundResolvedCall,
    signature: Option<&CallableSignature>,
    result: bray_symbols::TypeId,
    callable: &CallableTypeData,
    defaults: &[(CallableParameterSymbolId, CallableParameterDefaultProviderSymbolId)],
) -> bool {
    if callable.result() != result {
        return false;
    }

    match signature {
        Some(signature)
            if callable.parameters().len() == signature.parameters().len()
                && callable
                    .parameters()
                    .iter()
                    .zip(signature.parameters())
                    .all(|(parameter, signature)| parameter.ty() == signature.ty())
                && defaults.windows(2).all(|pair| pair[0].0 != pair[1].0)
                && defaults
                    .iter()
                    .all(|(parameter, _)| signature.parameters().iter().any(|item| item.parameter() == *parameter)) => {
        }
        None if defaults.is_empty() => {}
        Some(_) | None => return false,
    }

    match resolution.result() {
        bray_bound_tree::BoundCallResult::Immediate(selected) => selected == result,
        bray_bound_tree::BoundCallResult::LazyFuture(future) => future.completion_type() == result,
    }
}

fn visit_selected_witnesses(
    resolution: &bray_bound_tree::BoundResolvedCall,
    evidence: &[ImplementationSelectionEvidence],
    on_witness: &mut impl FnMut(SelectedImplementationWitness),
) -> Option<()> {
    if evidence.windows(2).any(|pair| pair[0].requirement() == pair[1].requirement()) {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in visit_selected_witnesses"
        );
    }

    if evidence.len() != resolution.implementation_witnesses().len() {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in visit_selected_witnesses"
        );
    }

    for (index, selection) in evidence.iter().enumerate() {
        let ImplementationSelection::Selected(witness) = selection.selection() else {
            return None;
        };

        if resolution.implementation_witnesses().binary_search(witness).is_err()
            || evidence[..index].iter().any(
                |prior| matches!(prior.selection(), ImplementationSelection::Selected(prior) if *prior == *witness),
            )
        {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in visit_selected_witnesses"
            );
        }

        on_witness(SelectedImplementationWitness::new(selection.requirement(), *witness));
    }

    Some(())
}

fn callable_type<'view, C>(request: CheckerUnitView<'view, C>, callable_type: bray_symbols::TypeId) -> &'view TypeData
where
    C: CheckerRequestContext + ?Sized,
{
    let data = request.semantic_values().type_data(callable_type);

    let TypeData::Callable(_) = data else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in callable_type"
        );
    };

    data
}

enum ReceiverApplicability {
    Applicable(Option<SelectedReceiver>),
    Incompatible(SelectionCandidateRejectionReason),
    Recovered,
}

fn select_receiver<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    actual: Option<super::super::ReceiverSelection>,
    expected: Option<bray_symbols::ReceiverParameterSignature>,
) -> ReceiverApplicability
where
    C: CheckerRequestContext + ?Sized,
{
    let (Some(actual), Some(expected)) = (actual, expected) else {
        return if actual.is_none() && expected.is_none() {
            ReceiverApplicability::Applicable(None)
        } else {
            ReceiverApplicability::Incompatible(SelectionCandidateRejectionReason::ReceiverPresence {
                provided: actual.is_some(),
                required: expected.is_some(),
            })
        };
    };

    // A borrow lends the value it reaches, so a method that consumes that value can't be called through it.
    let consumes = expected.mode().consumes();

    let consumes_view =
        consumes && matches!(request.semantic_values().type_data(expected.ty()), TypeData::TraitView(_));

    let expression = if consumes_view {
        consumed_view_source(request, types, actual.expression(), expected.ty())
    } else {
        actual.expression()
    };

    let actual_type = expression_type(types, expression);

    if actual_type.is_recovered() {
        return ReceiverApplicability::Recovered;
    }

    let Some(borrow) = receiver_type_supports(request, actual_type.ty(), expected.ty()) else {
        return ReceiverApplicability::Incompatible(SelectionCandidateRejectionReason::ReceiverType {
            provided: actual_type.ty(),
            required: expected.ty(),
        });
    };

    let capability = match borrow {
        Some(BorrowKind::Shared) if consumes => ReceiverCapability::Shared,
        Some(BorrowKind::Mutable) if consumes => ReceiverCapability::Mutable,
        _ => actual.capability(),
    };

    if !receiver_capability_supports(capability, expected.mode()) {
        return ReceiverApplicability::Incompatible(SelectionCandidateRejectionReason::ReceiverCapability {
            provided: capability,
            required: expected.mode(),
        });
    }

    // No storage can hold the value of a trait view on its own, so the whole box that owns it moves into the call.
    let target = if consumes_view {
        owned_view(request.semantic_values(), actual_type.ty())
    } else {
        expected.ty()
    };

    ReceiverApplicability::Applicable(Some(SelectedReceiver::new(
        expression,
        expected.parameter(),
        expected.mode(),
        actual_type.ty(),
        target,
    )))
}

/// Returns the expression that gives the box of a consumed trait view. In `job.*.run()` that is `job`, because `job.*`
/// names the value inside the box.
fn consumed_view_source<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    mut expression: BoundExpressionId,
    view: bray_symbols::TypeId,
) -> BoundExpressionId
where
    C: CheckerRequestContext + ?Sized,
{
    while expression_type(types, expression).ty() == view
        && let Some(BoundExpression::MemberAccess(access)) = request.view().expression(expression)
        && access.selector() == Some(&BoundMemberSelector::Target)
    {
        expression = access.receiver();
    }

    expression
}

/// Returns the box that owns the value of a trait view, reached from a type that holds the view in boxes alone.
fn owned_view(values: &bray_symbols::SemanticValueStore, mut ty: bray_symbols::TypeId) -> bray_symbols::TypeId {
    while !values.is_owned_view(ty) {
        let TypeData::OwnedIndirection { target, .. } = values.type_data(ty) else {
            panic!("a consumed trait view belongs to a box: {ty:?}");
        };

        ty = *target;
    }

    ty
}

/// Follows the borrows and boxes that a receiver holds to the expected type, as implicit projection does. Returns the
/// weakest kind of borrow on the way when the receiver reaches the type.
fn receiver_type_supports<C>(
    request: CheckerUnitView<'_, C>,
    mut actual: bray_symbols::TypeId,
    expected: bray_symbols::TypeId,
) -> Option<Option<BorrowKind>>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut borrow = None;

    loop {
        if actual == expected {
            return Some(borrow);
        }

        match request.semantic_values().type_data(actual) {
            TypeData::Borrow { target, kind } => {
                if borrow != Some(BorrowKind::Shared) {
                    borrow = Some(*kind);
                }

                actual = *target;
            }
            TypeData::OwnedIndirection { target, .. } => actual = *target,
            _ => return None,
        }
    }
}

const fn receiver_capability_supports(actual: ReceiverCapability, expected: ReceiverMode) -> bool {
    match expected {
        ReceiverMode::Shared => true,
        ReceiverMode::Mutable => {
            matches!(actual, ReceiverCapability::Mutable | ReceiverCapability::OwnedMutable)
        }
        ReceiverMode::Consuming => {
            matches!(actual, ReceiverCapability::Owned | ReceiverCapability::OwnedMutable)
        }
        ReceiverMode::ConsumingMutable => matches!(actual, ReceiverCapability::OwnedMutable),
    }
}
