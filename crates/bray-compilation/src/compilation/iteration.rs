use std::sync::Arc;

use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundIterationSource, BoundStructuredExpressionKind, BoundUnit, BoundUnitKey,
    IterationSourceMode, SelectedIterationProtocolOperation, SelectedIterationSource, SelectedIterationTypes,
};
use bray_checker::semantic_unit_context;
use bray_checker::{
    CandidateSelection, DefaultSemanticSelector, IterationSourceCandidate, IterationSourceSelectionRequest,
    SemanticSelector,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticResult, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, BorrowKind, CheckedConstraintKind, ExactSymbolId, ImplementationInstanceData,
    ImplementationRequirementKey, ImplementationSelection, MemberLookupResult, NamedTypeSymbolId, StructSymbolId,
    SymbolKey, TraitApplicationId, TraitCallableMemberSymbolId, TraitSymbolId, TraitTypeMemberSymbolId, TypeData,
    TypeId,
};

use super::Compilation;
use super::binder::{CompilationBindingContext, binding_query_error};
use super::checker::{CompilationCheckerContext, checker_result};
use super::implementation::{
    TypeValuedMemberResolution, callable_instance, implementation_callable_instance, implementation_fulfillments,
    implementation_requirement, selected_type_valued_member,
};

use super::trait_refinement::{applied_refined_trait_application, trait_member_name};
use super::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::compilation::generic_constraint::ConstraintEvidence;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, IterationSourceQueryKey};

#[derive(Clone, Copy)]
struct IterationInput {
    expression: BoundExpressionId,
    source: BoundExpressionId,
    mode: IterationSourceMode,
    source_type: TypeId,
    subject_type: TypeId,
    protocol: bray_symbols::CompilerKnownIterationProtocol,
}

impl Compilation {
    /// Returns the exact selected protocol operations for one iteration source occurrence.
    pub fn iteration_source(
        &self,
        unit: BoundUnitKey,
        expression: BoundExpressionId,
    ) -> Result<Arc<DiagnosticResult<Option<SelectedIterationSource>>>, FactQueryError> {
        self.iteration_source_with_cancellation(unit, expression, &self.state.cancellation)
    }

    pub(in crate::compilation) fn iteration_source_with_cancellation(
        &self,
        unit: BoundUnitKey,
        expression: BoundExpressionId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<Option<SelectedIterationSource>>>, FactQueryError> {
        let key = IterationSourceQueryKey::new(unit, expression);
        let cell = self.state.iteration_sources.cell(key.clone())?;

        let result = cell.get_or_compute(
            &self.state.fact_runtime,
            CompilationFactKey::IterationSource(key.clone()),
            cancellation,
            || self.compute_iteration_source(&key, cancellation).map(Arc::new),
        )?;

        Ok(Arc::clone(result))
    }

    fn compute_iteration_source(
        &self,
        key: &IterationSourceQueryKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<SelectedIterationSource>>, FactQueryError> {
        let semantics = self.expression_semantics_with_cancellation(key.unit().clone(), cancellation)?;

        let selected = semantics.result().value().selections().entries().iter().find_map(|entry| {
            if entry.expression() == key.expression()
                && let bray_bound_tree::SemanticSelection::Iteration(selection) = entry.selection()
            {
                return Some(selection.clone());
            }

            None
        });

        Ok(DiagnosticResult::new(selected, semantics.result().diagnostics().clone()))
    }

    pub(in crate::compilation) fn select_iteration_source(
        &self,
        key: &IterationSourceQueryKey,
        bound: &BoundUnit,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<SelectedIterationSource>>, FactQueryError> {
        let types = semantics.types();
        let mut diagnostics = DiagnosticBag::new();

        let (source, mode) = iteration_source(bound, key.expression())?;

        let source_type = types.expression(source).ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Expression { unit: key.unit().clone(), expression: source },
                SemanticQueryViolation::Missing(SemanticDataKind::Type),
            )
        })?;

        if source_type.is_recovered() {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        let binding_context = self.binding_context_for(key.unit(), cancellation)?;

        let protocol = self.iteration_protocol()?;

        let source_type = source_type.ty();

        let subject_type = iteration_subject_type(binding_context.semantic_values(), source_type, mode)?;

        let input = IterationInput {
            expression: key.expression(),
            source,
            mode,
            source_type,
            subject_type,
            protocol,
        };

        let context = self.checker_context_for(key.unit(), cancellation)?;
        let semantic_context = semantic_unit_context(context.symbols(), bound);

        let evidence = bray_checker::active_constraint_evidence(&context, &semantic_context, &mut diagnostics)?;

        let (candidates, is_deferred) =
            self.iteration_candidates(&context, input, &evidence, cancellation, &mut diagnostics)?;

        if is_deferred {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        let selection = select_iteration(bound, key.expression(), source, mode, candidates, &context)?;

        let (selection, selection_diagnostics) = selection.into_parts();

        diagnostics.add_range(selection_diagnostics);

        let selected = match selection {
            CandidateSelection::Selected(selection) => {
                let selection =
                    if self.is_finite_cursor(&binding_context, selection.cursor_type(), &evidence, cancellation)? {
                        selection.finite()
                    } else {
                        selection
                    };

                if let Some(error) = self.fold_requirement_error(bound, key.expression(), &selection, cancellation)? {
                    diagnostics.add(error);

                    return Ok(DiagnosticResult::new(None, diagnostics));
                }

                Some(selection)
            }
            CandidateSelection::Failed(_) => None,
        };

        Ok(DiagnosticResult::new(selected, diagnostics))
    }

    /// Returns the error for `all` or `any` over a source whose elements aren't `bool`, or whose cursor doesn't
    /// implement `FiniteIterator`, as their declarations require.
    fn fold_requirement_error(
        &self,
        bound: &BoundUnit,
        expression: BoundExpressionId,
        selection: &SelectedIterationSource,
        cancellation: &CancellationToken,
    ) -> Result<Option<Diagnostic>, FactQueryError> {
        let Some(BoundExpression::Structured(fold)) = bound.view().expression(expression) else {
            return Ok(None);
        };

        if !matches!(
            fold.kind(),
            BoundStructuredExpressionKind::BooleanAllFold | BoundStructuredExpressionKind::BooleanAnyFold
        ) {
            return Ok(None);
        }

        let values = self.semantic_value_store()?;

        let boolean = self
            .available_compiler_known_symbols()
            .representation_symbol::<StructSymbolId>(RepresentationRole::ScalarBool);

        let (kind, label, ty) = match values.type_data(selection.element_type()) {
            TypeData::Named {
                definition: NamedTypeSymbolId::Struct(definition), ..
            } if Some(*definition) == boolean => {
                if selection.is_finite() {
                    return Ok(None);
                }

                (
                    DiagnosticKind::CheckingFoldCursorNotFinite,
                    DiagnosticLabelKind::FoldCursorNotFinite,
                    selection.cursor_type(),
                )
            }
            // The source has an error of its own.
            TypeData::Error => return Ok(None),
            _ => (
                DiagnosticKind::CheckingFoldElementNotBool,
                DiagnosticLabelKind::FoldElementNotBool,
                selection.element_type(),
            ),
        };

        let source = bound
            .view()
            .expression(selection.source())
            .expect("an iteration source belongs to its unit")
            .origin()
            .source_anchor()
            .syntax();

        let span = SourceSpan::new(source.source_id(), source.range());
        let checker = self.checker_context(cancellation)?;
        let ty = bray_checker::diagnostic_type(&checker, ty).map_err(FactQueryError::from)?;

        let error = Diagnostic::new(DiagnosticId::new(span.start().bytes()), kind, SeverityKind::Error)
            .with_arg(DiagnosticArg::actual_type(ty))
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(label, span));

        Ok(Some(if kind == DiagnosticKind::CheckingFoldCursorNotFinite {
            error.with_note(DiagnosticNote::new(DiagnosticNoteKind::ImplementFiniteIterator))
        } else {
            error
        }))
    }

    /// Returns the built-in `Iterable` and `Iterator` traits with their members.
    pub(in crate::compilation) fn iteration_protocol(
        &self,
    ) -> Result<bray_symbols::CompilerKnownIterationProtocol, FactQueryError> {
        Ok(self.available_compiler_known_symbols().iteration_protocol().ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Fact(CompilationFactKey::ProductSemantics),
                SemanticQueryViolation::Missing(SemanticDataKind::IterationProtocol),
            )
        })?)
    }

    /// Returns the built-in `FiniteIterator` trait.
    pub(in crate::compilation) fn finite_iterator_trait(&self) -> Result<TraitSymbolId, FactQueryError> {
        self.finite_iterator_symbol("FiniteIterator")
    }

    /// Returns the `remaining` function of the built-in `FiniteIterator` trait.
    pub(in crate::compilation) fn finite_iterator_remaining(
        &self,
    ) -> Result<TraitCallableMemberSymbolId, FactQueryError> {
        self.finite_iterator_symbol("FiniteIteratorRemaining")
    }

    fn finite_iterator_symbol<I: ExactSymbolId>(&self, key: &str) -> Result<I, FactQueryError> {
        Ok(bray_compiler_known::CompilerKnownDeclarationKey::try_new(key)
            .and_then(|key| self.available_compiler_known_symbols().declaration_symbol::<I>(&key))
            .ok_or_else(|| {
                SemanticQueryFailure::contract(
                    SemanticQueryContext::Fact(CompilationFactKey::ProductSemantics),
                    SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
                )
            })?)
    }

    /// Whether a cursor type implements `FiniteIterator` where the `evidence` constraints hold.
    pub(in crate::compilation) fn is_finite_cursor(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        cursor: TypeId,
        evidence: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let requirement = implementation_requirement(
            binding_context.semantic_values(),
            cursor,
            self.finite_iterator_trait()?,
            [],
            [],
        )?;

        if evidence.contains(&CheckedConstraintKind::TraitSatisfaction {
            subject: requirement.subject(),
            application: requirement.trait_application(),
        }) {
            return Ok(true);
        }

        let selection = self.implementation_selection_with_constraint_evidence(requirement, evidence, cancellation)?;

        Ok(matches!(selection.value(), ImplementationSelection::Selected(_)))
    }

    /// Returns every way to iterate over the source, and whether an implementation that may apply isn't settled yet.
    fn iteration_candidates(
        &self,
        checker: &CompilationCheckerContext<'_>,
        input: IterationInput,
        evidence: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(Vec<IterationSourceCandidate>, bool), FactQueryError> {
        let protocol = input.protocol;
        let mut candidates = Vec::new();

        let (iterables, mut is_deferred) = self.protocol_operations(
            checker,
            (input.subject_type, protocol.iterable_trait()),
            protocol.iterable_iterate(),
            evidence,
            cancellation,
            diagnostics,
        )?;

        for (iterable_key, iterable) in iterables {
            let mut types = Vec::with_capacity(2);

            for member in [protocol.iterable_cursor(), protocol.iterable_element()] {
                match protocol_type(checker, iterable, member, diagnostics)? {
                    TypeValuedMemberResolution::Resolved(ty) => types.push(ty),
                    TypeValuedMemberResolution::Invalid => {}
                    TypeValuedMemberResolution::Deferred => is_deferred = true,
                }
            }

            let [cursor_type, element_type] = types[..] else {
                continue;
            };

            let (iterators, is_iterator_deferred) = self.protocol_operations(
                checker,
                (cursor_type, protocol.iterator_trait()),
                protocol.iterator_next(),
                evidence,
                cancellation,
                diagnostics,
            )?;

            is_deferred |= is_iterator_deferred;

            for (iterator_key, iterator) in iterators {
                match protocol_type(checker, iterator, protocol.iterator_element(), diagnostics)? {
                    TypeValuedMemberResolution::Resolved(ty) if ty == element_type => {}
                    TypeValuedMemberResolution::Resolved(_) | TypeValuedMemberResolution::Invalid => continue,
                    TypeValuedMemberResolution::Deferred => {
                        is_deferred = true;

                        continue;
                    }
                }

                candidates.push(IterationSourceCandidate::new(
                    iterable_key.clone(),
                    iterator_key,
                    SelectedIterationSource::new(
                        input.expression,
                        BoundIterationSource::new(input.source, input.mode),
                        SelectedIterationTypes::new(input.source_type, cursor_type, element_type),
                        iterable,
                        iterator,
                    ),
                ));
            }
        }

        Ok((candidates, is_deferred))
    }

    /// Returns the operation `member` of each implementation that provides a trait for a type, with a key of the
    /// implementation, and whether an implementation that may apply isn't settled yet. Where no declared implementation
    /// applies, a constraint of the generic code around the iteration can provide the trait.
    fn protocol_operations(
        &self,
        checker: &CompilationCheckerContext<'_>,
        (subject, definition): (TypeId, TraitSymbolId),
        member: TraitCallableMemberSymbolId,
        evidence: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(Vec<(SymbolKey, SelectedIterationProtocolOperation)>, bool), FactQueryError> {
        let binding_context = checker.binding_context();
        let values = binding_context.semantic_values();
        let requirement = implementation_requirement(values, subject, definition, [], [])?;
        let arguments = values.trait_application_data(requirement.trait_application()).substitution();
        let declared = callable_instance(values, member.into(), [arguments])?;

        let candidates = self.implementation_candidate_set_result_with_cancellation(requirement, cancellation)?;

        diagnostics.add_range(candidates.diagnostics().clone());

        let mut operations = Vec::new();
        let mut is_deferred = false;

        for candidate in candidates.value().candidates() {
            match self.implementation_candidate_constraint_outcome_with_evidence(
                candidate,
                ConstraintEvidence::new(evidence),
                cancellation,
                diagnostics,
            )? {
                bray_symbols::ProofOutcome::Proven => {}
                bray_symbols::ProofOutcome::Disproven | bray_symbols::ProofOutcome::Recovered => continue,
                bray_symbols::ProofOutcome::Unknown => {
                    is_deferred = true;

                    continue;
                }
            }

            let fulfillments = implementation_fulfillments(binding_context, candidate.implementation())?;

            let Some(fulfillment) = implementation_callable_instance(
                binding_context,
                fulfillments.callables,
                member,
                arguments,
                candidate.substitution(),
            )?
            else {
                continue;
            };

            let witness = values
                .intern_implementation_instance(ImplementationInstanceData::new(
                    candidate.implementation(),
                    candidate.substitution(),
                ))
                .map_err(FactQueryError::SemanticValueStore)?;

            operations.push((
                candidate.key().clone(),
                SelectedIterationProtocolOperation::implemented(requirement, witness, declared, fulfillment.instance()),
            ));
        }

        let is_constrained = evidence.contains(&CheckedConstraintKind::TraitSatisfaction {
            subject,
            application: requirement.trait_application(),
        });

        if operations.is_empty() && is_constrained {
            let key = binding_context
                .symbols()
                .symbol_key(definition.into())
                .expect("a built-in trait has a key")
                .clone();

            let operation = match restated_operation(binding_context, requirement, member, evidence)? {
                Some(restated) => restated,
                None => SelectedIterationProtocolOperation::constrained(requirement, declared),
            };

            return Ok((vec![(key, operation)], false));
        }

        Ok((operations, is_deferred))
    }
}

/// Returns the operation of a refinement that restates `member`, when the constraints say that the type meets one. The
/// call follows the restated contract.
fn restated_operation(
    context: &CompilationBindingContext<'_>,
    requirement: ImplementationRequirementKey,
    member: TraitCallableMemberSymbolId,
    evidence: &[CheckedConstraintKind],
) -> Result<Option<SelectedIterationProtocolOperation>, FactQueryError> {
    let values = context.semantic_values();
    let name = trait_member_name(context, member)?;

    for constraint in evidence {
        let CheckedConstraintKind::TraitSatisfaction { subject, application } = *constraint else {
            continue;
        };

        if subject != requirement.subject()
            || applied_refined_trait_application(context, application).map_err(binding_query_error)?
                != Some(requirement.trait_application())
        {
            continue;
        }

        let refinement = values.trait_application_data(application);

        let MemberLookupResult::Found(AnySymbolId::TraitCallableMember(restated)) = context
            .lookup_member(refinement.definition().into(), name.as_str())
            .map_err(binding_query_error)?
        else {
            continue;
        };

        return Ok(Some(SelectedIterationProtocolOperation::constrained(
            ImplementationRequirementKey::new(subject, application),
            callable_instance(values, restated.into(), [refinement.substitution()])?,
        )));
    }

    Ok(None)
}

/// Returns the type that the implementation behind an operation gives to a type-valued member of its trait.
fn protocol_type(
    checker: &CompilationCheckerContext<'_>,
    operation: SelectedIterationProtocolOperation,
    member: TraitTypeMemberSymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<TypeValuedMemberResolution, FactQueryError> {
    let binding_context = checker.binding_context();
    let values = binding_context.semantic_values();

    let ty = match operation.witness() {
        Some(witness) => {
            let implementation = values.implementation_instance_data(witness);
            let fulfillments = implementation_fulfillments(binding_context, implementation.definition())?;

            match selected_type_valued_member(
                binding_context,
                implementation.substitution(),
                fulfillments.types,
                member,
                diagnostics,
            )? {
                TypeValuedMemberResolution::Resolved(ty) => ty,
                unresolved => return Ok(unresolved),
            }
        }
        None => {
            let application = operation.requirement().trait_application();

            values.intern_type(TypeData::TypeValuedMemberProjection {
                subject: operation.requirement().subject(),
                application: applied_refined_trait_application(binding_context, application)
                    .map_err(binding_query_error)?
                    .unwrap_or(application),
                member,
            })?
        }
    };

    let ty = bray_checker::normalize_type_valued_members(checker, ty, diagnostics).map_err(FactQueryError::from)?;

    Ok(TypeValuedMemberResolution::Resolved(ty))
}

/// What an implementation of `Iterable` guarantees about its cursor.
pub(in crate::compilation) struct CursorGuarantee {
    /// The cursor type and the `Iterator` application that it satisfies.
    pub(in crate::compilation) iterator: (TypeId, TraitApplicationId),
    /// The element type of the cursor and that of the `Iterable` type, which are equal.
    pub(in crate::compilation) elements: (TypeId, TypeId),
}

/// Returns what the trait `application` says about the cursor of `subject`, or nothing when it isn't `Iterable`.
pub(in crate::compilation) fn cursor_guarantee(
    context: &CompilationBindingContext<'_>,
    subject: TypeId,
    application: TraitApplicationId,
) -> Result<Option<CursorGuarantee>, FactQueryError> {
    let values = context.semantic_values();

    let protocol = context.compilation().available_compiler_known_symbols().iteration_protocol();

    let Some(protocol) = protocol
        .filter(|protocol| values.trait_application_data(application).definition() == protocol.iterable_trait())
    else {
        return Ok(None);
    };

    let member = |subject, application, member| {
        values.intern_type(TypeData::TypeValuedMemberProjection { subject, application, member })
    };

    let cursor = member(subject, application, protocol.iterable_cursor())?;

    let iterator = implementation_requirement(values, cursor, protocol.iterator_trait(), [], [])?.trait_application();

    Ok(Some(CursorGuarantee {
        iterator: (cursor, iterator),
        elements: (
            member(cursor, iterator, protocol.iterator_element())?,
            member(subject, application, protocol.iterable_element())?,
        ),
    }))
}

fn iteration_subject_type(
    values: &bray_symbols::SemanticValueStore,
    source_type: TypeId,
    mode: IterationSourceMode,
) -> Result<TypeId, FactQueryError> {
    let borrow_kind = match mode {
        IterationSourceMode::Shared => Some(BorrowKind::Shared),
        IterationSourceMode::Mutable => Some(BorrowKind::Mutable),
        IterationSourceMode::Move => None,
    };

    let Some(kind) = borrow_kind else {
        return Ok(source_type);
    };

    values
        .intern_type(TypeData::Borrow { kind, target: source_type })
        .map_err(FactQueryError::SemanticValueStore)
}

fn iteration_source(
    unit: &BoundUnit,
    expression: BoundExpressionId,
) -> Result<(BoundExpressionId, IterationSourceMode), FactQueryError> {
    unit.view()
        .expression(expression)
        .and_then(BoundExpression::iteration_source)
        .ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Expression { unit: unit.key().clone(), expression },
                SemanticQueryViolation::Missing(SemanticDataKind::IterationSource),
            )
            .into()
        })
}

fn select_iteration(
    bound: &BoundUnit,
    expression: BoundExpressionId,
    source: BoundExpressionId,
    mode: IterationSourceMode,
    candidates: Vec<IterationSourceCandidate>,
    context: &CompilationCheckerContext<'_>,
) -> Result<DiagnosticResult<CandidateSelection<SelectedIterationSource>>, FactQueryError> {
    let semantic_context = semantic_unit_context(context.symbols(), bound);

    let unit = bray_checker::CheckerUnitView::new(bound, &semantic_context, context);

    let request = IterationSourceSelectionRequest::new(expression, source, mode, candidates);

    checker_result(DefaultSemanticSelector.select_iteration_source(unit, &request))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_binder::{BindingQueryContext, SymbolQueryProvider};
    use bray_bound_tree::{
        AnyBoundNodeId, BoundExpression, BoundStructuredExpressionKind, BoundWalkControl, BoundWalkEvent,
        BoundWalkOutcome, IterationSourceMode, SemanticSelection, walk_bound_unit_view,
    };
    use bray_compiler_known::RepresentationRole;
    use bray_diagnostics::{DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticSelectionKind};
    use bray_symbols::{
        BorrowKind, ImplementationCoherenceQuery, ImplementationSymbolId, NamedTypeSymbolId, SemanticValueStore,
        StructSymbolId, SymbolKind, SymbolOrigin, SymbolQueryRequest, TypeData,
    };
    use bray_testing::assert_goal_state_diagnostic_kind;

    use crate::CancellationToken;
    use crate::test_support::{compilation, source_callable_body_key};

    use super::{IterationInput, iteration_source, iteration_subject_type, select_iteration};
    use crate::compilation::substitution::empty_substitution;

    #[test]
    fn shared_generator_iteration_selects_copyable_values() {
        assert_generator_protocol(
            r#"module app;
            func main() {
                let values = { each item in 0..3 { yield item > 0; } };
                for item in values { }
            }"#,
            bray_compiler_known::ImplementationHook::GeneratorSharedIterate,
            bray_compiler_known::ImplementationHook::GeneratorSharedNext,
        );
    }

    #[test]
    fn consuming_generator_iteration_selects_non_copyable_values() {
        assert_generator_protocol(
            r#"module app;
            struct Item { value: i32; }
            func main() {
                let values = { each item in 0..3 { yield Item { value = item }; } };
                for item in move values { }
            }"#,
            bray_compiler_known::ImplementationHook::GeneratorMoveIterate,
            bray_compiler_known::ImplementationHook::GeneratorMoveNext,
        );
    }

    #[test]
    fn shared_generator_iteration_reuses_generic_copyability_evidence() {
        assert_generator_protocol(
            r#"module app;
            func main<T>(pos value: T) with(T: Copyable) {
                let values = { each item in 0..1 { yield value; } };
                for item in values { }
            }"#,
            bray_compiler_known::ImplementationHook::GeneratorSharedIterate,
            bray_compiler_known::ImplementationHook::GeneratorSharedNext,
        );
    }

    #[test]
    fn shared_generator_iteration_rejects_non_copyable_values() {
        let compilation = compilation(
            r#"module app;
            struct Item { value: i32; }
            func main() {
                let values = { each item in 0..3 { yield Item { value = item }; } };
                for item in values { }
            }"#,
        );

        let key = source_callable_body_key(&compilation);

        let bound = compilation.bound_unit(key.clone()).expect("generator consumer must bind");

        let selected = compilation
            .iteration_source(key, iteration_expression(bound.value()))
            .expect("generator protocol selection must publish");

        assert!(selected.value().is_none());

        assert!(
            selected
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingNoApplicableCandidate),
            "{:?}",
            compilation.check_diagnostics()
        );
    }

    fn assert_generator_protocol(
        source: &str,
        iterate: bray_compiler_known::ImplementationHook,
        next: bray_compiler_known::ImplementationHook,
    ) {
        let compilation = compilation(source);
        let key = source_callable_body_key(&compilation);

        let bound = compilation.bound_unit(key.clone()).expect("generator consumer must bind");

        let selected = compilation
            .iteration_source(key, iteration_expression(bound.value()))
            .expect("generator protocol selection must publish");

        assert!(selected.diagnostics().is_empty(), "{:?}", selected.diagnostics());

        let selected = selected
            .value()
            .as_ref()
            .unwrap_or_else(|| panic!("generator protocol must be selected: {:?}", compilation.check_diagnostics()));

        let symbols = compilation.available_compiler_known_symbols();

        assert_eq!(
            symbols.symbol_implementation(selected.iterate().definition().symbol()),
            Some(iterate)
        );

        assert_eq!(symbols.symbol_implementation(selected.next().definition().symbol()), Some(next));

        let values = compilation
            .semantic_value_store()
            .expect("selected element retains its semantic values");

        let source_type = values.type_data(selected.source_type());

        let TypeData::Generator(element) = source_type else {
            panic!("selected source retains the structural generator type");
        };

        assert_eq!(selected.element_type(), *element);
        assert_ne!(selected.cursor_type(), selected.source_type());

        let TypeData::Named { definition, .. } = *values.type_data(selected.cursor_type()) else {
            panic!("selected generator cursor retains its declared representation");
        };

        let representation = compilation
            .declared_type_representation(definition)
            .expect("catalog cursor representation must be checked");

        assert!(
            !representation.value().is_incomplete(),
            "catalog cursor has a complete body and ordinary stored fields"
        );

        if !values.type_is_concrete(selected.source_type()) {
            return;
        }

        let target = compilation.mir_target();

        let receiver = if iterate == bray_compiler_known::ImplementationHook::GeneratorSharedIterate {
            values
                .intern_type(TypeData::Borrow {
                    kind: BorrowKind::Shared,
                    target: selected.source_type(),
                })
                .expect("shared generator receiver type must intern")
        } else {
            selected.source_type()
        };

        let cursor_receiver = values
            .intern_type(TypeData::Borrow {
                kind: BorrowKind::Mutable,
                target: selected.cursor_type(),
            })
            .expect("mutable cursor receiver type must intern");

        let step = values
            .intern_type(TypeData::Nullable(selected.element_type()))
            .expect("iterator step type must intern");

        for (callable, hook, parameter, result) in [
            (selected.iterate(), iterate, receiver, selected.cursor_type()),
            (selected.next(), next, cursor_receiver, step),
        ] {
            let mir = bray_lowering::lower_iteration_callable(
                values,
                symbols,
                bray_testing::test_mir_unit(1).unit(),
                callable,
                hook,
                &[parameter],
                result,
                &target,
            )
            .expect("selected generator callable must realize");

            assert_eq!(mir.validate(), Ok(()), "standalone {hook:?} must establish valid MIR");
        }
    }

    #[test]
    fn iteration_subject_types_follow_the_selected_access_mode() {
        let values = match SemanticValueStore::try_new() {
            Ok(values) => values,
            Err(error) => panic!("semantic values must be available: {error:?}"),
        };

        let source = match values.intern_type(TypeData::Error) {
            Ok(source) => source,
            Err(error) => panic!("source type must be internable: {error:?}"),
        };

        let shared = match iteration_subject_type(&values, source, IterationSourceMode::Shared) {
            Ok(subject) => subject,
            Err(error) => panic!("shared subject must be available: {error:?}"),
        };

        let mutable = match iteration_subject_type(&values, source, IterationSourceMode::Mutable) {
            Ok(subject) => subject,
            Err(error) => panic!("mutable subject must be available: {error:?}"),
        };

        assert_eq!(
            values.type_data(shared),
            &TypeData::Borrow { kind: BorrowKind::Shared, target: source }
        );

        assert_eq!(
            values.type_data(mutable),
            &TypeData::Borrow { kind: BorrowKind::Mutable, target: source }
        );

        assert_eq!(iteration_subject_type(&values, source, IterationSourceMode::Move), Ok(source));
    }

    #[test]
    fn iteration_source_queries_are_narrow_cached_and_diagnostic_backed() {
        let compilation = compilation(concat!(
            "module app;\n",
            "func main()\n",
            "{\n",
            "    let items: i32 = 1;\n",
            "    for item in items\n",
            "    {\n",
            "    }\n",
            "}\n",
        ));

        let key = source_callable_body_key(&compilation);

        let bound = match compilation.bound_unit(key.clone()) {
            Ok(bound) => bound,
            Err(error) => panic!("bound unit must be available: {error:?}"),
        };

        let iteration = iteration_expression(bound.value());

        let first = match compilation.iteration_source(key.clone(), iteration) {
            Ok(result) => result,
            Err(error) => panic!("iteration selection must publish: {error:?}"),
        };

        let second = match compilation.iteration_source(key, iteration) {
            Ok(result) => result,
            Err(error) => panic!("iteration selection must be reusable: {error:?}"),
        };

        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(*first.value(), None);

        let diagnostic = first
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingNoApplicableCandidate);

        let Some(diagnostic) = diagnostic else {
            panic!(
                "iteration diagnostics must report unavailable protocols: {:?}",
                first.diagnostics()
            );
        };

        assert_eq!(
            diagnostic.args(),
            &[DiagnosticArg::selection_kind(
                DiagnosticSelectionKind::IterationSource
            )]
        );

        assert_goal_state_diagnostic_kind(first.diagnostics(), DiagnosticKind::CheckingNoApplicableCandidate);
    }

    #[test]
    fn range_iteration_selects_i32_protocols() {
        let compilation = compilation(concat!(
            "module app;\n",
            "func main()\n",
            "{\n",
            "    for value in 0..4\n",
            "    {\n",
            "    }\n",
            "}\n",
        ));

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        let key = source_callable_body_key(&compilation);

        let bound = compilation
            .bound_unit(key.clone())
            .unwrap_or_else(|error| panic!("range unit must bind: {error:?}"));

        let range = find_expression(bound.value(), |expression| {
            matches!(
                expression,
                BoundExpression::Structured(expression)
                    if expression.kind() == BoundStructuredExpressionKind::Range
            )
        });

        let types = compilation
            .expression_types(key.clone())
            .unwrap_or_else(|error| panic!("range types must publish: {error:?}"));

        let range_type = types
            .value()
            .expression(range)
            .map(|result| result.ty())
            .unwrap_or_else(|| panic!("range expression must have a type"));

        let element = compilation
            .available_compiler_known_symbols()
            .unary_representation_argument(
                compilation
                    .semantic_value_store()
                    .unwrap_or_else(|error| panic!("semantic values must publish: {error:?}")),
                RepresentationRole::Range,
                range_type,
            )
            .unwrap_or_else(|| panic!("range type must retain its element"));

        assert_eq!(
            compilation.available_compiler_known_symbols().symbol_representation(
                match compilation
                    .semantic_value_store()
                    .unwrap_or_else(|error| panic!("semantic values must publish: {error:?}"))
                    .type_data(element)
                {
                    TypeData::Named {
                        definition: NamedTypeSymbolId::Struct(definition), ..
                    } => *definition,
                    _ => panic!("range element must be a named integer"),
                },
            ),
            Some(RepresentationRole::ScalarI32)
        );

        let iteration = iteration_expression(bound.value());

        let selection = compilation
            .iteration_source(key, iteration)
            .unwrap_or_else(|error| panic!("range iteration must select: {error:?}"));

        assert!(selection.value().is_some());
    }

    #[test]
    fn range_bounds_require_one_integer_type() {
        let non_integer = compilation(concat!(
            "module app;\n",
            "func main()\n",
            "{\n",
            "    let range: Range<bool> = false..true;\n",
            "}\n",
        ));

        assert_goal_state_diagnostic_kind(
            non_integer.check_diagnostics(),
            DiagnosticKind::CheckingRangeElementTypeMustBeInteger,
        );

        let mismatched = compilation(concat!(
            "module app;\n",
            "func main()\n",
            "{\n",
            "    let start: i32 = 0;\n",
            "    let end: u32 = 4;\n",
            "    let range = start..end;\n",
            "}\n",
        ));

        assert_goal_state_diagnostic_kind(mismatched.check_diagnostics(), DiagnosticKind::CheckingDifferentValueTypes);

        let invalid_type = compilation(concat!(
            "module app;\n",
            "struct InvalidRange\n",
            "{\n",
            "    value: Range<bool>;\n",
            "}\n",
        ));

        assert_goal_state_diagnostic_kind(
            invalid_type.check_diagnostics(),
            DiagnosticKind::CheckingRangeElementTypeMustBeInteger,
        );
    }

    #[test]
    fn iteration_candidates_select_exact_protocol_fulfillments() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Items\n",
            "{\n",
            "}\n",
            "\n",
            "struct ItemsCursor\n",
            "{\n",
            "}\n",
            "\n",
            "impl &Items(Iterable)\n",
            "{\n",
            "    type Element = bool;\n",
            "    type Cursor = ItemsCursor;\n",
            "\n",
            "    consume func iterate() -> ItemsCursor\n",
            "    {\n",
            "    }\n",
            "}\n",
            "\n",
            "impl ItemsCursor(Iterator)\n",
            "{\n",
            "    type Element = bool;\n",
            "\n",
            "    mut func next() -> bool?\n",
            "    {\n",
            "    }\n",
            "}\n",
            "\n",
            "impl ItemsCursor(FiniteIterator) {}\n",
            "\n",
            "func main()\n",
            "{\n",
            "    let items: Items = Items {};\n",
            "    let folded_all: bool = all(&items);\n",
            "    let folded_any: bool = any(&items);\n",
            "\n",
            "    for item in items\n",
            "    {\n",
            "        yield item;\n",
            "    }\n",
            "}\n",
        ));

        let key = source_callable_body_key(&compilation);

        let bound = match compilation.bound_unit(key.clone()) {
            Ok(bound) => bound,
            Err(error) => panic!("bound unit must be available: {error:?}"),
        };

        let iteration = iteration_expression(bound.value());

        let (source, mode) = match iteration_source(bound.value(), iteration) {
            Ok(source) => source,
            Err(error) => panic!("iteration source must be available: {error:?}"),
        };

        let cancellation = CancellationToken::new();

        let binding_context = match compilation.binding_context_for(&key, &cancellation) {
            Ok(binding_context) => binding_context,
            Err(error) => panic!("binder context must be available: {error:?}"),
        };

        let structures = binding_context
            .symbols()
            .structures()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let [items, cursor] = structures.as_slice() else {
            panic!("test source must declare Items and ItemsCursor");
        };

        let source_type = named_type(&binding_context, items.id());
        let cursor_type = named_type(&binding_context, cursor.id());

        let boolean = binding_context
            .symbols()
            .compiler_known_provider()
            .role_registry()
            .representation_symbol::<StructSymbolId>(RepresentationRole::ScalarBool)
            .unwrap_or_else(|| panic!("compiler-known bool must be available"));

        let element_type = named_type(&binding_context, boolean);

        let subject_type = iteration_subject_type(binding_context.semantic_values(), source_type, mode)
            .unwrap_or_else(|error| panic!("iteration subject must be available: {error:?}"));

        let protocol = compilation
            .available_compiler_known_symbols()
            .iteration_protocol()
            .unwrap_or_else(|| panic!("iteration protocol must be available"));

        let implementation = binding_context
            .symbols()
            .unnamed_trait_implementations()
            .iter()
            .find(|implementation| implementation.origin() == SymbolOrigin::Source)
            .unwrap_or_else(|| panic!("test source must declare an Iterable implementation"));

        let coherence = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(
                ImplementationSymbolId::UnnamedTrait(implementation.id()),
            ))
            .unwrap_or_else(|error| panic!("implementation coherence must publish: {error:?}"));

        assert!(coherence.diagnostics().is_empty(), "{:?}", coherence.diagnostics());

        assert_eq!(coherence.value().subject(), subject_type);

        let application = coherence
            .value()
            .trait_application()
            .unwrap_or_else(|| panic!("Iterable implementation must retain its trait"));

        let application = binding_context.semantic_values().trait_application_data(application);

        assert_eq!(application.definition(), protocol.iterable_trait());

        let mut diagnostics = DiagnosticBag::new();

        let context = compilation
            .checker_context_for(&key, &cancellation)
            .unwrap_or_else(|error| panic!("checker context must be available: {error:?}"));

        let candidates = compilation
            .iteration_candidates(
                &context,
                IterationInput {
                    expression: iteration,
                    source,
                    mode,
                    source_type,
                    subject_type,
                    protocol,
                },
                &[],
                &cancellation,
                &mut diagnostics,
            )
            .unwrap_or_else(|error| panic!("iteration candidates must be available: {error:?}"));

        assert!(!candidates.1);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        let selected = select_iteration(bound.value(), iteration, source, mode, candidates.0, &context)
            .unwrap_or_else(|error| panic!("iteration selection must complete: {error:?}"));

        assert!(selected.diagnostics().is_empty(), "{:?}", selected.diagnostics());

        let bray_checker::CandidateSelection::Selected(selected) = selected.value() else {
            panic!("valid iteration protocols must be selected");
        };

        assert_eq!(selected.mode(), IterationSourceMode::Shared);
        assert_eq!(selected.source_type(), source_type);
        assert_eq!(selected.cursor_type(), cursor_type);
        assert_eq!(selected.element_type(), element_type);
        assert_eq!(selected.iterable().requirement().subject(), subject_type);
        assert_eq!(selected.iterator().requirement().subject(), cursor_type);

        let iterable_witness = binding_context.semantic_values().implementation_instance_data(
            selected.iterable().witness().expect("the source declares the implementation"),
        );

        let iterator_witness = binding_context.semantic_values().implementation_instance_data(
            selected.iterator().witness().expect("the source declares the implementation"),
        );

        assert_ne!(iterable_witness.definition(), iterator_witness.definition());

        assert_eq!(
            selected.iterable().member().definition().symbol().kind(),
            SymbolKind::TraitCallableMember
        );

        assert_eq!(
            selected.iterate().definition().symbol().kind(),
            SymbolKind::TraitCallableFulfillment
        );

        assert_eq!(
            selected.iterator().member().definition().symbol().kind(),
            SymbolKind::TraitCallableMember
        );

        assert_eq!(
            selected.next().definition().symbol().kind(),
            SymbolKind::TraitCallableFulfillment
        );

        let types = compilation
            .expression_types(key.clone())
            .unwrap_or_else(|error| panic!("final expression types must publish: {error:?}"));

        let selections = compilation
            .semantic_selections(key)
            .unwrap_or_else(|error| panic!("final semantic selections must publish: {error:?}"));

        assert!(matches!(
            selections.value().expression(iteration),
            Some(SemanticSelection::Iteration(selection))
                if selection.iterate() == selected.iterate()
                    && selection.next() == selected.next()
        ));

        let boolean_all = boolean_fold_expression(bound.value(), BoundStructuredExpressionKind::BooleanAllFold);

        assert!(matches!(
            selections.value().expression(boolean_all),
            Some(SemanticSelection::Iteration(selection))
                if selection.iterate() == selected.iterate()
                    && selection.next() == selected.next()
        ));

        let boolean_any = boolean_fold_expression(bound.value(), BoundStructuredExpressionKind::BooleanAnyFold);

        assert!(matches!(
            selections.value().expression(boolean_any),
            Some(SemanticSelection::Iteration(selection))
                if selection.iterate() == selected.iterate()
                    && selection.next() == selected.next()
        ));

        let reference = iteration_binding_reference_expression(bound.value());

        let actual = types
            .value()
            .expression(reference)
            .map(|result| result.ty())
            .unwrap_or_else(|| panic!("iteration binding reference must have a final type"));

        assert_eq!(
            binding_context.semantic_values().type_data(actual),
            binding_context.semantic_values().type_data(element_type),
            "{:?}",
            types.diagnostics()
        );
    }

    fn iteration_expression(unit: &bray_bound_tree::BoundUnit) -> bray_bound_tree::BoundExpressionId {
        find_expression(unit, |expression| matches!(expression, BoundExpression::For(_)))
    }

    fn boolean_fold_expression(
        unit: &bray_bound_tree::BoundUnit,
        kind: BoundStructuredExpressionKind,
    ) -> bray_bound_tree::BoundExpressionId {
        find_expression(unit, |expression| {
            matches!(
                expression,
                BoundExpression::Structured(expression)
                    if expression.kind() == kind
            )
        })
    }

    fn find_expression(
        unit: &bray_bound_tree::BoundUnit,
        predicate: impl Fn(&BoundExpression) -> bool,
    ) -> bray_bound_tree::BoundExpressionId {
        unit.tree()
            .expressions()
            .find_map(|(expression, node)| predicate(node).then_some(expression))
            .unwrap_or_else(|| panic!("test source must bind the expected expression"))
    }

    fn iteration_binding_reference_expression(unit: &bray_bound_tree::BoundUnit) -> bray_bound_tree::BoundExpressionId {
        let mut reference = None;

        let outcome = walk_bound_unit_view(unit.view(), unit.root(), |event| {
            let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) = event else {
                return BoundWalkControl::Continue;
            };

            let is_binding_reference = match unit.view().expression(expression) {
                Some(BoundExpression::PatternReference(reference)) => reference.name().as_str() == "item",
                Some(BoundExpression::Name(name)) => {
                    let bray_bound_tree::BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding)) =
                        name.target()
                    else {
                        return BoundWalkControl::Continue;
                    };

                    unit.local_symbols()
                        .binding(binding)
                        .is_some_and(|binding| binding.name().as_str() == "item")
                }
                _ => false,
            };

            if is_binding_reference {
                reference = Some(expression);

                return BoundWalkControl::Stop;
            }

            BoundWalkControl::Continue
        });

        assert_eq!(outcome, BoundWalkOutcome::Stopped);

        match reference {
            Some(reference) => reference,
            None => panic!("test source must bind one iteration pattern reference"),
        }
    }

    fn named_type(
        binding_context: &super::CompilationBindingContext<'_>,
        definition: StructSymbolId,
    ) -> bray_symbols::TypeId {
        let substitution = empty_substitution(binding_context.semantic_values(), definition.into())
            .unwrap_or_else(|error| panic!("type substitution must be interned: {error:?}"));

        binding_context
            .semantic_values()
            .intern_type(TypeData::Named {
                definition: NamedTypeSymbolId::Struct(definition),
                substitution,
            })
            .unwrap_or_else(|error| panic!("named type must be interned: {error:?}"))
    }
}
