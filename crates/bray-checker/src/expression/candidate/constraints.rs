use std::collections::BTreeSet;

use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{DiagnosticBag, DiagnosticNoteKind};
use bray_symbols::{
    CheckedConstraintKind, ConstantTermData, ConstantValueKind, GenericConstraintObligationKey,
    GenericConstraintsQuery, GenericOwnerId, GenericTypeConstraintsQuery, ImplementationRequirementKey,
    ImplementationSelection, ProofOutcome, SymbolQueryRequest, TypeCondition, TypeId,
};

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

    generic_constraint_outcome(request, obligation, diagnostics)
}

/// Keeps a candidate whose constraints hold, with the implementations they select. A candidate whose constraints are
/// disproven can give the hint for the error when no candidate remains. A constraint that nothing decides doesn't hold.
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
        // What the enclosing declarations state doesn't give an open type the condition.
        ProofOutcome::Unknown => {
            if rejection_hint.is_none() {
                *rejection_hint = candidate_condition_rejection(request, &candidate, diagnostics)?;
            }
        }
        ProofOutcome::Recovered => {}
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
}

/// Returns why a candidate whose constraints were disproven was rejected, or nothing when no more is known.
///
/// A recognized integer arithmetic policy has one constraint, that its type argument is an integer type. Any other
/// candidate gets a hint when one of its constraints reads `X(Comparable<X>).TOTAL_ORDER` and that is `false`.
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

    let Some(substitution) = candidate.generic_substitution() else {
        return Ok(None);
    };

    let owner = request.semantic_values().generic_substitution_data(substitution).owner();

    let required = request.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))?;

    let total_order = request
        .available_compiler_known_symbols()
        .declaration_symbol::<bray_symbols::TraitConstantMemberSymbolId>(
            &bray_compiler_known::CompilerKnownDeclarationKey::try_new("ComparableTotalOrder")
                .expect("the total order constant has a valid key"),
        );

    let values = request.semantic_values();

    for constraint in required.value().constraints() {
        let CheckedConstraintKind::Predicate(predicate) = constraint.kind() else {
            continue;
        };

        let Some(condition) = predicate.condition() else {
            continue;
        };

        let condition = values
            .substitute_constant_term(condition, substitution)
            .expect("checked generic predicate substitution belongs to its semantic store");

        let mut read = condition;

        while let ConstantTermData::Typed { term, .. } = values.constant_term_data(read) {
            read = *term;
        }

        let ConstantTermData::TraitConstant { requirement, member } = values.constant_term_data(read) else {
            continue;
        };

        if Some(*member) != total_order || !values.constant_term_is_closed(condition) {
            continue;
        }

        // Without the implementation, the trait constraint fails first and `TOTAL_ORDER` has no value.
        let selection = request.implementation_selection_with_constraint_evidence(*requirement, &[])?;

        diagnostics.extend(selection.diagnostics().iter().cloned());

        if !matches!(selection.value(), ImplementationSelection::Selected(_)) {
            continue;
        }

        let boolean = crate::representation::representation_type(request, RepresentationRole::ScalarBool);

        let (value, evaluated) = request.context().evaluate_closed_constant(condition, boolean)?.into_parts();

        diagnostics.extend(evaluated.iter().cloned());

        if value.is_some_and(|value| values.constant_value_data(value).kind() == &ConstantValueKind::Boolean(false)) {
            return Ok(Some(CandidateRejection::Hint(DiagnosticNoteKind::UseTotallyOrderedType)));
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
            let active = active_generic_constraints(request, diagnostics, &mut normalizer)?;

            premises = Some(condition_premises(request, &active)?);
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

/// Returns the type conditions that some active constraints state, with copyable types as disposable.
fn condition_premises<C>(
    request: CheckerUnitView<'_, C>,
    active: &BTreeSet<CheckedConstraintKind>,
) -> CheckerQueryResult<Vec<(TypeCondition, TypeId)>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut premises = Vec::new();

    for constraint in active.iter().copied() {
        match constraint {
            CheckedConstraintKind::Condition { condition, subject } => premises.push((condition, subject)),
            // A copyable type declares no finalizer or destructor, so it can end anywhere.
            CheckedConstraintKind::TraitSatisfaction { subject, .. }
                if request
                    .context()
                    .statically_establishes_copyability(request.semantic_context(), subject)? =>
            {
                premises.push((TypeCondition::Disposable, subject));
            }
            _ => {}
        }
    }

    Ok(premises)
}

/// Checks static obligations using established lexical premises and cached instance evaluation.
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
    if active_constraints_prove(request, obligation, diagnostics)? {
        return Ok(ProofOutcome::Proven);
    }

    let result = request.generic_constraints(obligation)?;

    diagnostics.extend(result.diagnostics().iter().cloned());

    Ok(*result.value())
}

fn active_constraints_prove<C>(
    request: CheckerUnitView<'_, C>,
    obligation: GenericConstraintObligationKey,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<bool, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let required =
        request.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(obligation.owner()))?;

    if required.diagnostics().has_errors() {
        diagnostics.extend(required.diagnostics().iter().cloned());

        return Ok(false);
    }

    if required.value().constraints().is_empty() {
        return Ok(true);
    }

    let mut normalizer = crate::TypeNormalizer::new(request.context(), None);
    let active = active_generic_constraints(request, diagnostics, &mut normalizer)?;
    let evidence = active.iter().copied().collect::<Vec<_>>();

    for constraint in required.value().constraints() {
        let (subject, application) = match constraint.kind() {
            CheckedConstraintKind::TraitSatisfaction { subject, application } => (subject, application),
            CheckedConstraintKind::Predicate(predicate) => {
                let Some(condition) = predicate.condition() else {
                    return Ok(false);
                };

                let condition = request
                    .semantic_values()
                    .substitute_constant_term(condition, obligation.substitution())
                    .expect("checked generic predicate substitution belongs to its semantic store");

                let predicate =
                    normalizer.normalize_predicate(predicate.with_condition(Some(condition), predicate.domain()))?;

                diagnostics.extend(normalizer.take_diagnostics());

                let condition = predicate
                    .condition()
                    .expect("normalized static predicate retains its condition");

                if active.iter().any(|constraint| {
                    matches!(constraint,
                    CheckedConstraintKind::Predicate(candidate)
                        if candidate.domain() == predicate.domain() && candidate.condition() == Some(condition))
                }) {
                    continue;
                }

                return Ok(false);
            }
            CheckedConstraintKind::TypeEquality { left, right } => {
                let values = request.semantic_values();

                let left = values
                    .substitute_type(left, obligation.substitution())
                    .expect("checked equality substitution is valid");

                let right = values
                    .substitute_type(right, obligation.substitution())
                    .expect("checked equality substitution is valid");

                let equal = normalizer.normalize_type(left)? == normalizer.normalize_type(right)?;

                diagnostics.extend(normalizer.take_diagnostics());

                if !equal {
                    return Ok(false);
                }

                continue;
            }
            CheckedConstraintKind::Condition { condition, subject } => {
                let subject = request
                    .semantic_values()
                    .substitute_type(subject, obligation.substitution())
                    .expect("checked condition substitution is valid");

                let subject = normalizer.normalize_type(subject)?;

                diagnostics.extend(normalizer.take_diagnostics());

                let premises = condition_premises(request, &active)?;

                if !request.context().type_condition_holds(condition, subject, &premises)? {
                    return Ok(false);
                }

                continue;
            }
        };

        let subject = request
            .semantic_values()
            .substitute_type(subject, obligation.substitution())
            .unwrap_or_else(|error| {
                panic!("active_constraints_prove must satisfy its checked construction contract: {error:?}")
            });

        let application = request
            .semantic_values()
            .substitute_trait_application(application, obligation.substitution())
            .unwrap_or_else(|error| {
                panic!("active_constraints_prove must satisfy its checked construction contract: {error:?}")
            });

        let subject = normalizer.normalize_type(subject)?;
        let application = normalizer.normalize_trait_application(application)?;

        diagnostics.extend(normalizer.take_diagnostics());

        if active.contains(&CheckedConstraintKind::TraitSatisfaction { subject, application }) {
            continue;
        }

        if crate::is_built_in_conversion(request.context(), subject, application) {
            continue;
        }

        let requirement = ImplementationRequirementKey::new(subject, application);

        let selection = request.implementation_selection_with_constraint_evidence(requirement, &evidence)?;

        diagnostics.extend(selection.diagnostics().iter().cloned());

        if !matches!(selection.value(), ImplementationSelection::Selected(_)) {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Returns the normalized constraints of the caller's generic scopes.
pub fn active_constraint_evidence<C>(
    request: CheckerUnitView<'_, C>,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<Vec<CheckedConstraintKind>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let mut normalizer = crate::TypeNormalizer::new(request.context(), None);
    let active = active_generic_constraints(request, diagnostics, &mut normalizer)?;

    Ok(active.into_iter().collect())
}

fn active_generic_constraints<C>(
    request: CheckerUnitView<'_, C>,
    diagnostics: &mut DiagnosticBag,
    normalizer: &mut crate::TypeNormalizer<'_, C>,
) -> CheckerQueryResult<BTreeSet<CheckedConstraintKind>, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<GenericConstraintsQuery>
        + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
        + ?Sized,
{
    let mut active = BTreeSet::new();

    let Some(mut owner) = request.symbols().symbol_for_key(request.unit().key().declared_owner()) else {
        panic!("bound generic context retains its declaration identity");
    };

    loop {
        if let Some(generic_owner) = GenericOwnerId::try_new(owner) {
            let scope = request
                .context()
                .generic_constraint_scope(request.semantic_context(), generic_owner)?;

            diagnostics.extend(scope.diagnostics().iter().cloned());

            let constraints = match scope.value() {
                crate::GenericConstraintScope::Unavailable => {
                    let Some(container) = request.symbols().containing_symbol(owner) else {
                        break;
                    };

                    owner = container;
                    continue;
                }
                crate::GenericConstraintScope::TypeHeader => {
                    request
                        .resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(generic_owner))?
                }
                crate::GenericConstraintScope::Complete => {
                    request.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(generic_owner))?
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

        let Some(container) = request.symbols().containing_symbol(owner) else {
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

    let evidence = active_generic_constraints(request, diagnostics, &mut normalizer)?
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

        let subject = normalizer.normalize_type(subject)?;
        let application = normalizer.normalize_trait_application(application)?;

        diagnostics.extend(normalizer.take_diagnostics());

        if crate::is_built_in_conversion(request.context(), subject, application) {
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
