use std::collections::BTreeSet;

use bray_compiler_known::CompilerKnownDeclarationKey;
use bray_diagnostics::{DiagnosticBag, DiagnosticNoteKind, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, CheckedConstraintKind, GenericConstraintObligationKey, GenericConstraintsQuery, GenericOwnerId,
    GenericSubstitutionId, GenericTypeConstraintsQuery, ImplementationRequirementKey, ImplementationSelection,
    ProofOutcome, SelfTypeContext, SymbolQueryRequest, TraitSymbolId, TypeCondition, TypeData, TypeId,
};

use super::super::generic_inference::InferenceFailure;
use crate::{
    CallableCandidate, CheckerQueryError, CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider,
    CheckerUnitView,
};

fn candidate_constraint_outcome<C>(
    request: CheckerUnitView<'_, C>,
    candidate: &CallableCandidate,
    diagnostics: &mut DiagnosticBag,
) -> Result<ProofOutcome, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    // A callable value that names no declaration has no constraints.
    let Some(substitution_id) = candidate.generic_substitution() else {
        return Ok(ProofOutcome::Proven);
    };

    let substitution = request.semantic_values().generic_substitution_data(substitution_id);

    let obligation = GenericConstraintObligationKey::new(substitution.owner(), substitution_id);
    let outcome = generic_constraint_outcome(request, obligation, diagnostics)?;

    if outcome != ProofOutcome::Proven {
        return Ok(outcome);
    }

    constructor_implementation_outcome(request, candidate, substitution_id, diagnostics)
}

/// Proves the constraints of the implementation that declares a constructor. Every other member is found on its type,
/// where its implementation was already checked.
fn constructor_implementation_outcome<C>(
    request: CheckerUnitView<'_, C>,
    candidate: &CallableCandidate,
    substitution: GenericSubstitutionId,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<ProofOutcome, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let bray_bound_tree::BoundCallableTarget::Declaration(instance) = candidate.resolution().target() else {
        return Ok(ProofOutcome::Proven);
    };

    let constructor = instance.definition().symbol();

    if !matches!(constructor, AnySymbolId::Constructor(_)) {
        return Ok(ProofOutcome::Proven);
    }

    let Some(SelfTypeContext::Implementation(implementation)) =
        request.context().enclosing_self_type_context(constructor)?
    else {
        return Ok(ProofOutcome::Proven);
    };

    let owner = GenericOwnerId::try_new(implementation.into_any()).expect("an implementation is a generic owner");

    let substitution = request
        .semantic_values()
        .inherit_generic_substitution(substitution, owner)
        .expect("a constructor's arguments include those of its implementation");

    generic_constraint_outcome(request, GenericConstraintObligationKey::new(owner, substitution), diagnostics)
}

/// Keeps a candidate whose constraints hold, with the implementations they select. A candidate whose constraints are
/// disproven can give the hint for the error when no candidate remains. A constraint that nothing decides doesn't hold. A
/// constraint with an error of its own doesn't rule out the candidate, so that the call has no other error.
pub(super) fn admit_candidate<C>(
    request: CheckerUnitView<'_, C>,
    candidate: CallableCandidate,
    admitted: &mut Vec<CallableCandidate>,
    rejection_hint: &mut Option<CandidateRejection>,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<(), C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    match candidate_constraint_outcome(request, &candidate, diagnostics)? {
        ProofOutcome::Proven => {
            let selections = generic_constraint_implementation_selections(request, &candidate, diagnostics)?;

            admitted.push(candidate.with_implementation_selections(selections));
        }
        ProofOutcome::Disproven => {
            if rejection_hint.is_none() {
                *rejection_hint = disproven_candidate_hint(request, &candidate, diagnostics)?;
            }
        }
        // What the enclosing declarations state doesn't give an open type the condition or the refinement.
        ProofOutcome::Unknown => {
            if rejection_hint.is_none() {
                *rejection_hint = candidate_condition_rejection(request, &candidate, diagnostics)?;
            }

            if rejection_hint.is_none() {
                *rejection_hint = unmet_refinement_hint(request, &candidate, diagnostics)?;
            }
        }
        ProofOutcome::Recovered => admitted.push(candidate),
    }

    Ok(())
}

/// Why the only candidates of a call were rejected, when that says more than that none applies.
#[derive(Clone, Copy, Debug)]
pub(super) enum CandidateRejection {
    /// A hint for the error that no candidate applies.
    Hint(DiagnosticNoteKind),
    /// A type that the call gives doesn't satisfy a type condition of the candidate.
    Condition {
        condition: TypeCondition,
        subject: TypeId,
    },
    /// The arguments of the call don't decide the generic arguments that it leaves out.
    GenericArguments(InferenceFailure),
}

/// Returns why a candidate whose constraints were disproven was rejected, or nothing when no more is known.
///
/// A recognized integer arithmetic policy has one constraint, that its type argument is an integer type. Any other
/// candidate gets a hint when it asks for a trait refinement of a type that implements the refined trait.
fn disproven_candidate_hint<C>(
    request: CheckerUnitView<'_, C>,
    candidate: &CallableCandidate,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<Option<CandidateRejection>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let bray_bound_tree::BoundCallableTarget::Declaration(instance) = candidate.resolution().target() else {
        return Ok(None);
    };

    if request
        .implementation_hook(instance.definition().symbol())?
        .is_some_and(|hook| hook.hook().is_integer_arithmetic())
    {
        return Ok(Some(CandidateRejection::Hint(
            DiagnosticNoteKind::IntegerPolicyNeedsIntegerType,
        )));
    }

    if let Some(rejection) = candidate_condition_rejection(request, candidate, diagnostics)? {
        return Ok(Some(rejection));
    }

    unmet_refinement_hint(request, candidate, diagnostics)
}

/// Returns a hint when a candidate asks for a trait refinement of a type that implements the refined trait, or that the
/// enclosing declarations require to implement it.
fn unmet_refinement_hint<C>(
    request: CheckerUnitView<'_, C>,
    candidate: &CallableCandidate,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<Option<CandidateRejection>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let Some(substitution) = candidate.generic_substitution() else {
        return Ok(None);
    };

    let owner = request.semantic_values().generic_substitution_data(substitution).owner();

    let required = request.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))?;

    let values = request.semantic_values();
    let mut normalizer = crate::TypeNormalizer::new(request.context(), None);

    for constraint in required.value().constraints() {
        let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint.kind() else {
            continue;
        };

        let subject = values
            .substitute_type(subject, substitution)
            .expect("checked generic constraint substitution belongs to its semantic store");

        let application = values
            .substitute_trait_application(application, substitution)
            .expect("checked generic constraint substitution belongs to its semantic store");

        let subject = normalizer.normalize_type(subject)?;
        let application = normalizer.normalize_trait_application(application)?;

        diagnostics.extend(normalizer.take_diagnostics());

        let Some(refined) = request.context().refined_trait_application(application)? else {
            continue;
        };

        let active =
            active_generic_constraints(request.context(), request.semantic_context(), diagnostics, &mut normalizer)?;

        let is_required = active.contains(&CheckedConstraintKind::TraitSatisfaction { subject, application: refined });

        // A type that implements the refined trait misses the refinement only through what its declarations promise.
        let selection = request.implementation_selection_with_constraint_evidence(
            ImplementationRequirementKey::new(subject, refined),
            &[],
        )?;

        diagnostics.extend(selection.diagnostics().iter().cloned());

        if is_required || matches!(selection.value(), ImplementationSelection::Selected(_)) {
            return Ok(Some(CandidateRejection::Hint(DiagnosticNoteKind::MeetTraitRefinement)));
        }
    }

    Ok(None)
}

/// Returns the first type condition of a candidate that a type of the call doesn't satisfy, where the constraints of
/// the enclosing declarations hold.
fn candidate_condition_rejection<C>(
    request: CheckerUnitView<'_, C>,
    candidate: &CallableCandidate,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<Option<CandidateRejection>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let Some(substitution) = candidate.generic_substitution() else {
        return Ok(None);
    };

    let owner = request.semantic_values().generic_substitution_data(substitution).owner();
    let required = request.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))?;
    let constraints = required.value().constraints();
    let mut normalizer = crate::TypeNormalizer::new(request.context(), None);
    let mut premises = None;

    for constraint in constraints {
        let CheckedConstraintKind::Condition { condition, subject } = constraint.kind() else {
            continue;
        };

        let subject = request
            .semantic_values()
            .substitute_type(subject, substitution)
            .expect("checked condition substitution is valid");

        let subject = normalizer.normalize_type(subject)?;

        if premises.is_none() {
            let active = active_generic_constraints(
                request.context(),
                request.semantic_context(),
                diagnostics,
                &mut normalizer,
            )?;

            premises = Some(condition_premises(request.context(), &active));
        }

        let premises = premises.as_deref().expect("the premises were just found");

        if !request.context().type_condition_holds(condition, subject, premises)? {
            diagnostics.extend(normalizer.take_diagnostics());

            return Ok(Some(CandidateRejection::Condition { condition, subject }));
        }
    }

    diagnostics.extend(normalizer.take_diagnostics());

    Ok(None)
}

/// Returns the type conditions that some constraints state, with copyable types as disposable.
fn condition_premises<C>(context: &C, constraints: &BTreeSet<CheckedConstraintKind>) -> Vec<(TypeCondition, TypeId)>
where
    C: CheckerRequestContext + ?Sized,
{
    let stated = constraints.iter().filter_map(|constraint| match *constraint {
        CheckedConstraintKind::Condition { condition, subject } => Some((condition, subject)),
        _ => None,
    });

    // A copyable type declares no finalizer or destructor, so it can end anywhere.
    let copyable = copyable_subjects(context, constraints).map(|subject| (TypeCondition::Disposable, subject));

    stated.chain(copyable).collect()
}

/// Proves the constraints of a generic declaration where a unit uses it.
pub fn generic_constraint_outcome<C>(
    request: CheckerUnitView<'_, C>,
    obligation: GenericConstraintObligationKey,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<ProofOutcome, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    constraint_outcome(request.context(), obligation, diagnostics, |normalizer, diagnostics| {
        active_generic_constraints(request.context(), request.semantic_context(), diagnostics, normalizer)
    })
}

/// Proves the constraints of a generic declaration where another declaration uses it, such as in its signature.
pub fn declared_constraint_outcome<C>(
    context: &C,
    declaration: AnySymbolId,
    obligation: GenericConstraintObligationKey,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<ProofOutcome, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    constraint_outcome(context, obligation, diagnostics, |normalizer, diagnostics| {
        let mut active = surrounding_constraints(context, declaration, diagnostics, normalizer, |_| {
            Ok(DiagnosticResult::without_diagnostics(crate::GenericConstraintScope::Complete))
        })?;

        for constraint in context.declaration_placement_constraints(declaration)? {
            active.insert(normalizer.normalize_constraint(constraint)?.kind());
        }

        diagnostics.extend(normalizer.take_diagnostics());

        Ok(active)
    })
}

/// Proves constraints from what the surrounding declarations state, and otherwise from the arguments themselves.
fn constraint_outcome<'context, C>(
    context: &'context C,
    obligation: GenericConstraintObligationKey,
    diagnostics: &mut DiagnosticBag,
    surrounding: impl FnOnce(
        &mut crate::TypeNormalizer<'context, C>,
        &mut DiagnosticBag,
    ) -> CheckerQueryResult<BTreeSet<CheckedConstraintKind>, C::UpstreamError>,
) -> CheckerQueryResult<ProofOutcome, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    if surrounding_constraints_prove(context, obligation, diagnostics, surrounding)? {
        return Ok(ProofOutcome::Proven);
    }

    let result = context.generic_constraints(obligation)?;

    diagnostics.extend(result.diagnostics().iter().cloned());

    Ok(*result.value())
}

fn surrounding_constraints_prove<'context, C>(
    context: &'context C,
    obligation: GenericConstraintObligationKey,
    diagnostics: &mut DiagnosticBag,
    surrounding: impl FnOnce(
        &mut crate::TypeNormalizer<'context, C>,
        &mut DiagnosticBag,
    ) -> CheckerQueryResult<BTreeSet<CheckedConstraintKind>, C::UpstreamError>,
) -> CheckerQueryResult<bool, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let required =
        context.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(obligation.owner()))?;

    if required.diagnostics().has_errors() {
        diagnostics.extend(required.diagnostics().iter().cloned());

        return Ok(false);
    }

    if required.value().constraints().is_empty() {
        return Ok(true);
    }

    let mut normalizer = crate::TypeNormalizer::new(context, None);
    let active = surrounding(&mut normalizer, diagnostics)?;

    for constraint in required.value().constraints() {
        if constrains_implementing_type(context.semantic_values(), obligation.owner(), constraint.kind()) {
            continue;
        }

        let required = context
            .semantic_values()
            .substitute_value(&constraint.kind(), obligation.substitution())
            .expect("a checked constraint belongs to its semantic store");

        if constraint_follows(context, required, &active, diagnostics)? {
            continue;
        }

        // A predicate about arguments that are known holds or fails, whatever the other arguments are.
        if constraint.predicate().is_some_and(|predicate| predicate.condition().is_some()) {
            let decided = context.generic_constraint(obligation, constraint.ordinal())?;

            diagnostics.extend(decided.diagnostics().iter().cloned());

            if *decided.value() == ProofOutcome::Proven {
                continue;
            }
        }

        return Ok(false);
    }

    Ok(true)
}

/// Whether a constraint follows from the `known` ones, which are normalized. A constant predicate follows only when one
/// of them states it.
pub fn constraint_follows<C>(
    context: &C,
    constraint: CheckedConstraintKind,
    known: &BTreeSet<CheckedConstraintKind>,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut normalizer = crate::TypeNormalizer::new(context, None);

    let constraint = normalizer.normalize_constraint_types(constraint)?;

    diagnostics.extend(normalizer.take_diagnostics());

    if known.contains(&constraint) {
        return Ok(true);
    }

    match constraint {
        CheckedConstraintKind::Predicate(predicate) => Ok(predicate.condition().is_some()
            && known.iter().any(|candidate| {
                matches!(candidate, CheckedConstraintKind::Predicate(candidate)
                    if candidate.domain() == predicate.domain() && candidate.condition() == predicate.condition())
            })),
        CheckedConstraintKind::TypeEquality { left, right } => Ok(left == right),
        CheckedConstraintKind::Condition { condition, subject } => {
            context.type_condition_holds(condition, subject, &condition_premises(context, known))
        }
        CheckedConstraintKind::TraitSatisfaction { subject, application } => {
            if crate::is_built_in_conversion(context, subject, application)? {
                return Ok(true);
            }

            let definition = context.semantic_values().trait_application_data(application).definition();

            if Some(definition) == copyable_trait(context) {
                let copyable = copyable_subjects(context, known).collect::<Vec<_>>();

                return crate::storage::type_is_copyable_with(context, &copyable, subject, diagnostics);
            }

            let known = known.iter().copied().collect::<Vec<_>>();
            let refined = context.refined_trait_application(application)?;

            let selection = context.implementation_selection_with_constraint_evidence(
                ImplementationRequirementKey::new(subject, refined.unwrap_or(application)),
                &known,
            )?;

            diagnostics.extend(selection.diagnostics().iter().cloned());

            match (selection.value(), refined) {
                (ImplementationSelection::Selected(implementation), Some(_)) => {
                    context.implementation_meets_refinement((subject, application), *implementation, &known)
                }
                (ImplementationSelection::Selected(_), None) => Ok(true),
                _ => Ok(false),
            }
        }
    }
}

fn copyable_trait<C>(context: &C) -> Option<TraitSymbolId>
where
    C: CheckerRequestContext + ?Sized,
{
    let key = CompilerKnownDeclarationKey::try_new("Copyable")?;

    context.available_compiler_known_symbols().declaration_symbol(&key)
}

/// Returns the types that some constraints say are copyable.
fn copyable_subjects<C>(context: &C, constraints: &BTreeSet<CheckedConstraintKind>) -> impl Iterator<Item = TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    let copyable = copyable_trait(context);

    constraints.iter().filter_map(move |constraint| match *constraint {
        CheckedConstraintKind::TraitSatisfaction { subject, application }
            if Some(context.semantic_values().trait_application_data(application).definition()) == copyable =>
        {
            Some(subject)
        }
        _ => None,
    })
}

/// Whether a constraint of a trait is about the type that implements the trait. Each implementation proves such a
/// constraint, so naming the trait doesn't have to.
pub fn constrains_implementing_type(
    values: &bray_symbols::SemanticValueStore,
    owner: GenericOwnerId,
    constraint: CheckedConstraintKind,
) -> bool {
    let AnySymbolId::Trait(definition) = owner.symbol() else {
        return false;
    };

    let other = values.intern_type(TypeData::Error).expect("the error type is always available");

    let replaced = values
        .substitute_contextual_self_in_value(&constraint, SelfTypeContext::Trait(definition), other)
        .expect("a checked constraint belongs to its semantic store");

    replaced != constraint
}

/// Returns the normalized constraints of the caller's generic scopes.
pub fn active_constraint_evidence<C>(
    context: &C,
    semantic_context: &crate::SemanticUnitContext,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<Vec<CheckedConstraintKind>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let mut normalizer = crate::TypeNormalizer::new(context, None);
    let active = active_generic_constraints(context, semantic_context, diagnostics, &mut normalizer)?;

    Ok(active.into_iter().collect())
}

pub(super) fn active_generic_constraints<C>(
    context: &C,
    semantic_context: &crate::SemanticUnitContext,
    diagnostics: &mut DiagnosticBag,
    normalizer: &mut crate::TypeNormalizer<'_, C>,
) -> CheckerQueryResult<BTreeSet<CheckedConstraintKind>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let Some(owner) = context.symbols().symbol_for_key(semantic_context.key().declared_owner()) else {
        panic!("bound generic context retains its declaration identity");
    };

    let mut active = surrounding_constraints(context, owner, diagnostics, normalizer, |owner| {
        context.generic_constraint_scope(semantic_context, owner)
    })?;

    for constraint in context.placement_constraints(semantic_context)? {
        active.insert(normalizer.normalize_constraint(constraint)?.kind());
    }

    diagnostics.extend(normalizer.take_diagnostics());

    Ok(active)
}

/// Returns the normalized constraints of a declaration and of the declarations around it, as far as `scope` lets the
/// caller rely on them.
fn surrounding_constraints<C>(
    context: &C,
    mut owner: AnySymbolId,
    diagnostics: &mut DiagnosticBag,
    normalizer: &mut crate::TypeNormalizer<'_, C>,
    scope: impl Fn(GenericOwnerId) -> CheckerQueryResult<DiagnosticResult<crate::GenericConstraintScope>, C::UpstreamError>,
) -> CheckerQueryResult<BTreeSet<CheckedConstraintKind>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let mut active = BTreeSet::new();

    loop {
        if let Some(generic_owner) = GenericOwnerId::try_new(owner) {
            let scope = scope(generic_owner)?;

            diagnostics.extend(scope.diagnostics().iter().cloned());

            let constraints = match scope.value() {
                crate::GenericConstraintScope::Unavailable => {
                    let Some(container) = context.symbols().containing_symbol(owner) else {
                        break;
                    };

                    owner = container;
                    continue;
                }
                crate::GenericConstraintScope::TypeHeader => {
                    context
                        .resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(generic_owner))?
                }
                crate::GenericConstraintScope::Complete => {
                    context.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(generic_owner))?
                }
            };

            if constraints.diagnostics().has_errors() {
                diagnostics.extend(constraints.diagnostics().iter().cloned());
            } else {
                for constraint in constraints.value().constraints() {
                    active.insert(normalizer.normalize_constraint(*constraint)?.kind());
                }

                diagnostics.extend(normalizer.take_diagnostics());
            }
        }

        let Some(container) = context.symbols().containing_symbol(owner) else {
            break;
        };

        owner = container;
    }

    Ok(active)
}

fn generic_constraint_implementation_selections<C>(
    request: CheckerUnitView<'_, C>,
    candidate: &CallableCandidate,
    diagnostics: &mut DiagnosticBag,
) -> Result<Vec<crate::ImplementationSelectionEvidence>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let Some(substitution) = candidate.generic_substitution() else {
        return Ok(Vec::new());
    };

    let substitution_data = request.semantic_values().generic_substitution_data(substitution);

    let constraints =
        request.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(substitution_data.owner()))?;

    diagnostics.extend(constraints.diagnostics().iter().cloned());

    if constraints.diagnostics().has_errors() || constraints.value().constraints().is_empty() {
        return Ok(Vec::new());
    }

    let mut selections = Vec::new();
    let mut normalizer = crate::TypeNormalizer::new(request.context(), None);

    let evidence =
        active_generic_constraints(request.context(), request.semantic_context(), diagnostics, &mut normalizer)?
            .into_iter()
            .collect::<Vec<_>>();

    for constraint in constraints.value().constraints() {
        let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint.kind() else {
            continue;
        };

        let subject = request
            .semantic_values()
            .substitute_type(subject, substitution).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in generic_constraint_implementation_selections: {error:?}"));

        let application = request
            .semantic_values()
            .substitute_trait_application(application, substitution).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in generic_constraint_implementation_selections: {error:?}"));

        let stated = request
            .context()
            .stated_implementation(substitution, ImplementationRequirementKey::new(subject, application))?;

        if let Some(stated) = stated {
            selections.push(crate::ImplementationSelectionEvidence::new(
                ImplementationRequirementKey::new(subject, application),
                ImplementationSelection::Selected(stated),
            ));

            continue;
        }

        let subject = normalizer.normalize_type(subject)?;
        let application = normalizer.normalize_trait_application(application)?;

        diagnostics.extend(normalizer.take_diagnostics());

        if crate::is_built_in_conversion(request.context(), subject, application)? {
            continue;
        }

        let requirement = ImplementationRequirementKey::new(subject, application);

        let selection = request.implementation_selection_with_constraint_evidence(requirement, &evidence)?;

        diagnostics.extend(selection.diagnostics().iter().cloned());

        if matches!(selection.value(), ImplementationSelection::Selected(_)) {
            selections.push(crate::ImplementationSelectionEvidence::new(
                requirement,
                selection.value().clone(),
            ));
        }
    }

    Ok(selections)
}
