use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundUnitKey, BoundWalkControl,
    BoundWalkEvent, BoundWalkOutcome, SemanticSelection, SemanticSelectionEntry, walk_bound_unit_view,
};
use bray_checker::check_generic_arguments;
use bray_diagnostics::DiagnosticBag;
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, CallableInstanceData, CallableSignature, CallableSignatureQuery,
    GenericDeclarationTemplateQuery, GenericOwnerId, GenericSubstitutionData, GenericSubstitutionId, StaticSymbolId,
    SymbolQueryRequest, TypeId,
};
use bray_syntax::GenericArgumentListSyntax;

use super::support::{unit_contract_failure, unit_walk_failure};
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, type_binder};
use crate::compilation::checker::{CompilationCheckerContext, checker_result};
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

enum NamedReference {
    Callable(CallableDefinitionId),
    Static(StaticSymbolId),
}

impl Compilation {
    pub(super) fn named_reference_selections(
        &self,
        unit: bray_checker::CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        binding_context: &CompilationBindingContext<'_>,
        types: &bray_bound_tree::CheckedExpressionTypes,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<SemanticSelectionEntry>, DiagnosticBag), FactQueryError> {
        let bound = unit.unit();
        let key = bound.key();
        let checker_context = unit.context();

        let owner = declared_owner(binding_context, key)?;

        let mut entries = Vec::new();
        let mut diagnostics = DiagnosticBag::new();

        for entry in types.entries() {
            let expression = entry.expression();

            let node = bound.view().expression(expression).expect("a checked expression is committed");

            let BoundExpression::Name(name) = node else {
                continue;
            };

            let BoundReferenceTarget::Surface(symbol) = name.target() else {
                continue;
            };

            let reference = match symbol {
                AnySymbolId::Static(declaration) => NamedReference::Static(declaration),
                symbol => {
                    let Some(definition) = CallableDefinitionId::try_new(symbol) else {
                        continue;
                    };

                    NamedReference::Callable(definition)
                }
            };

            let mut signature_diagnostics = DiagnosticBag::new();

            let substitution = self.named_reference_substitution(
                binding_context,
                owner,
                symbol,
                *name,
                unit,
                &mut signature_diagnostics,
            )?;

            diagnostics = diagnostics.merged(&signature_diagnostics);

            let Some(substitution) = substitution else {
                if name.generic_argument_list().is_none() && !bound.view().is_callee(expression) {
                    let generic_owner =
                        GenericOwnerId::try_new(symbol).expect("checked named reference retains its generic owner");

                    let declaration = binding_context
                        .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(generic_owner))
                        .map_err(binding_query_error)?;

                    diagnostics.add(self.generic_reference_arity_diagnostic(
                        *name,
                        symbol,
                        declaration.value().parameters().len(),
                        0,
                    )?);
                }

                continue;
            };

            if matches!(reference, NamedReference::Callable(_)) && !bound.view().is_callee(expression) {
                let obligation = bray_symbols::GenericConstraintObligationKey::new(
                    GenericOwnerId::try_new(symbol).expect("callable reference has a generic owner"),
                    substitution,
                );

                let outcome = bray_checker::generic_constraint_outcome(unit, obligation, &mut diagnostics)
                    .map_err(FactQueryError::from)?;

                if outcome != bray_symbols::ProofOutcome::Proven {
                    if outcome != bray_symbols::ProofOutcome::Recovered {
                        let source = name.origin().source_anchor().syntax();

                        diagnostics.add(static_constraint_diagnostic(Some(SourceSpan::new(
                            source.source_id(),
                            source.range(),
                        ))));
                    }

                    continue;
                }
            }

            let selection = match reference {
                NamedReference::Callable(definition) => {
                    SemanticSelection::CallableReference(CallableInstanceData::new(definition, substitution))
                }
                NamedReference::Static(declaration) => {
                    let (selection, selection_diagnostics) = self.static_reference_selection(
                        declaration,
                        substitution,
                        cancellation,
                        binding_context,
                        Some({
                            let source = name.origin().source_anchor().syntax();

                            bray_source::SourceSpan::new(source.source_id(), source.range())
                        }),
                    )?;

                    diagnostics = diagnostics.merged(&selection_diagnostics);

                    SemanticSelection::StaticReference(selection)
                }
            };

            if let SemanticSelection::CallableReference(instance) = &selection
                && !bound.view().is_callee(expression)
                && let Some(expected) = types.expression(expression)
                && !expected.is_recovered()
                && let Some(actual) = self.resolve_callable_instance_signature(
                    binding_context,
                    *instance,
                    &KnownConditions::of_unit(key),
                    &mut signature_diagnostics,
                )?
            {
                diagnostics = diagnostics.merged(&signature_diagnostics);

                // A signature with an error doesn't show whether the function has the expected type.
                if signature_diagnostics.has_errors() {
                    entries.push(SemanticSelectionEntry::new(expression, selection));
                    continue;
                }

                let values = binding_context.semantic_values();
                let mut actual = actual;
                let expected_type = values.type_data(expected.ty());

                // A promise of the function can also limit what a call keeps and changes, so clauses need it too.
                let (is_callable, needs_promises) = match expected_type {
                    bray_symbols::TypeData::Callable(callable) => {
                        let phases = callable.phase_behaviors();

                        (true, phases.promises_execution() || !phases.body().clauses().is_empty())
                    }
                    _ => (false, false),
                };

                if is_callable {
                    actual = self.with_declared_clauses(binding_context, actual, *instance, cancellation)?;
                }

                if needs_promises
                    && !bray_checker::callable_contract_conversion_is_valid(
                        checker_context,
                        actual.callable_type(),
                        expected.ty(),
                    )?
                {
                    let mut promises = self.callable_declared_execution_promises(
                        instance.definition().symbol(),
                        &mut diagnostics,
                        cancellation,
                    )?;

                    if !binding_context.is_guard() {
                        promises.extend(
                            self.conditional_execution_promises(instance.definition().callable_symbol(), cancellation)?,
                        );
                    }

                    actual = actual
                        .with_execution_promises(values, &promises, instance.substitution())
                        .map_err(FactQueryError::from)?;
                }

                if bray_checker::callable_contract_conversion_is_valid(
                    checker_context,
                    actual.callable_type(),
                    expected.ty(),
                )? {
                    entries.push(SemanticSelectionEntry::new(expression, selection));
                    continue;
                }

                let anchor = name.origin().source_anchor().syntax();
                let span = SourceSpan::new(anchor.source_id(), anchor.range());

                diagnostics.add(
                    bray_diagnostics::Diagnostic::new(
                        bray_diagnostics::DiagnosticId::new(span.start().bytes()),
                        bray_diagnostics::DiagnosticKind::CheckingIncompatibleExpressionType,
                        bray_diagnostics::SeverityKind::Error,
                    )
                    .with_primary_span(span)
                    .with_label(bray_diagnostics::DiagnosticLabel::primary(
                        bray_diagnostics::DiagnosticLabelKind::IncompatibleExpressionType,
                        span,
                    ))
                    .with_arg(bray_diagnostics::DiagnosticArg::expected_type(bray_checker::diagnostic_type(
                        checker_context,
                        expected.ty(),
                    )?))
                    .with_arg(bray_diagnostics::DiagnosticArg::actual_type(
                        bray_checker::diagnostic_type(checker_context, actual.callable_type())?,
                    )),
                );
            }

            entries.push(SemanticSelectionEntry::new(expression, selection));
        }

        Ok((entries, diagnostics))
    }

    /// Returns the declared type of each function that a unit names as a value. A name with an error has none, because the
    /// selection of the reference reports it.
    pub(super) fn function_value_types(
        &self,
        unit: bray_checker::CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        binding_context: &CompilationBindingContext<'_>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(BoundExpressionId, TypeId)>, FactQueryError> {
        let view = unit.view();
        let mut names = Vec::new();

        let outcome = walk_bound_unit_view(view, unit.unit().root(), |event| {
            if let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) = event
                && let Some(BoundExpression::Name(name)) = view.expression(expression)
                && let BoundReferenceTarget::Surface(symbol) = name.target()
                && let Some(definition) = CallableDefinitionId::try_new(symbol)
                && !view.is_callee(expression)
            {
                names.push((expression, *name, symbol, definition));
            }

            BoundWalkControl::Continue
        });

        if outcome != BoundWalkOutcome::Completed {
            return Err(unit_walk_failure(unit.unit().key(), outcome));
        }

        let mut types = Vec::with_capacity(names.len());

        for (expression, name, symbol, definition) in names {
            let owner = declared_owner(binding_context, unit.unit().key())?;
            let mut reported = DiagnosticBag::new();

            let Some(substitution) =
                self.named_reference_substitution(binding_context, owner, symbol, name, unit, &mut reported)?
            else {
                continue;
            };

            if reported.has_errors() {
                continue;
            }

            let function = CallableInstanceData::new(definition, substitution);

            types.extend(self.function_type(function, cancellation)?.map(|ty| (expression, ty)));
        }

        Ok(types)
    }

    /// Returns the type of a function as a value, with what its declaration says about every call, or nothing when the
    /// declaration has an error.
    pub(in crate::compilation) fn function_type(
        &self,
        instance: CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        // The check of the declaration reports what is wrong with it.
        let mut reported = DiagnosticBag::new();

        let Some(signature) =
            self.resolve_callable_instance_signature(&context, instance, &KnownConditions::default(), &mut reported)?
        else {
            return Ok(None);
        };

        if reported.has_errors() {
            return Ok(None);
        }

        self.with_declared_clauses(&context, signature, instance, cancellation)
            .map(|signature| Some(signature.callable_type()))
    }

    /// Adds what the declaration of a function says about every call to its type.
    fn with_declared_clauses(
        &self,
        context: &CompilationBindingContext<'_>,
        signature: CallableSignature,
        instance: CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<CallableSignature, FactQueryError> {
        let values = context.semantic_values();

        let declared = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(
                instance.definition().callable_symbol(),
            ))
            .map_err(binding_query_error)?;

        let clauses = values
            .substitute_value(declared.value().clauses(), instance.substitution())
            .map_err(FactQueryError::SemanticValueStore)?;

        let clauses = self.normalized_clauses(&clauses, cancellation)?;

        signature.with_clauses(values, &clauses).map_err(FactQueryError::from)
    }

    fn generic_reference_arity_diagnostic(
        &self,
        name: bray_bound_tree::BoundNameExpression,
        symbol: AnySymbolId,
        expected: usize,
        actual: usize,
    ) -> Result<bray_diagnostics::Diagnostic, FactQueryError> {
        let anchor = name.origin().source_anchor().syntax();

        let Some(source) = self.syntax_source(anchor.source_id()) else {
            panic!("bound name reference {anchor:?} must belong to a compilation source");
        };

        bray_binder::generic_argument_count_diagnostic(source, anchor.range(), expected, actual).map_err(|cause| {
            crate::compilation::SemanticQueryFailure::GenericSubstitution {
                owner: GenericOwnerId::try_new(symbol),
                cause,
            }
            .into()
        })
    }

    fn named_reference_substitution<C>(
        &self,
        binding_context: &crate::compilation::binder::CompilationBindingContext<'_>,
        owner: AnySymbolId,
        symbol: AnySymbolId,
        name: bray_bound_tree::BoundNameExpression,
        unit: bray_checker::CheckerUnitView<'_, C>,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<GenericSubstitutionId>, FactQueryError>
    where
        C: bray_checker::CheckerRequestContext + ?Sized,
        C::UpstreamError: Into<FactQueryError>,
    {
        let generic_owner = GenericOwnerId::try_new(symbol).ok_or_else(|| {
            crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::Symbol(symbol),
                crate::compilation::SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: crate::compilation::SemanticSymbolCategory::GenericOwner,
                    actual: symbol.kind(),
                },
            )
        })?;

        let declaration = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(generic_owner))
            .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(declaration.diagnostics());

        let parameters = declaration.value().parameters();

        let resolved = match name.generic_argument_list() {
            Some(anchor) => {
                let arguments = anchor
                    .find_descendant::<GenericArgumentListSyntax>(self.syntax_tree())
                    .ok_or_else(|| {
                        crate::compilation::SemanticQueryFailure::located_contract(
                            crate::compilation::SemanticQueryContext::Symbol(symbol),
                            crate::compilation::SemanticQueryViolation::Missing(
                                crate::compilation::SemanticDataKind::Syntax,
                            ),
                            SourceSpan::new(anchor.source_id(), anchor.range()),
                        )
                    })?;

                let arguments = arguments.generic_arguments().collect::<Vec<_>>();

                if arguments.len() != parameters.len() {
                    diagnostics.add(self.generic_reference_arity_diagnostic(
                        name,
                        symbol,
                        parameters.len(),
                        arguments.len(),
                    )?);

                    return Ok(None);
                }

                let bound_arguments = type_binder(binding_context, owner)
                    .map_err(binding_query_error)?
                    .bind_call_generic_arguments(&arguments, parameters)
                    .map_err(binding_query_error)?;

                let (bound_arguments, argument_diagnostics) = bound_arguments.into_parts();

                *diagnostics = diagnostics.merged(&argument_diagnostics);

                let resolved = checker_result(check_generic_arguments(unit, &bound_arguments))?;

                let (resolved, resolution_diagnostics) = resolved.into_parts();

                *diagnostics = diagnostics.merged(&resolution_diagnostics);

                let Some(resolved) = resolved else {
                    return Ok(None);
                };

                resolved
            }
            None if parameters.is_empty() => Vec::new(),
            None => return Ok(None),
        };

        let substitution =
            GenericSubstitutionData::try_new(generic_owner, parameters.iter().copied(), resolved).map_err(|cause| {
                crate::compilation::SemanticQueryFailure::GenericSubstitution { owner: Some(generic_owner), cause }
            })?;

        binding_context
            .semantic_values()
            .intern_generic_substitution(substitution)
            .map(Some)
            .map_err(FactQueryError::SemanticValueStore)
    }
}

fn declared_owner(
    binding_context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
) -> Result<AnySymbolId, FactQueryError> {
    binding_context.symbols().symbol_for_key(key.declared_owner()).ok_or_else(|| {
        unit_contract_failure(
            key,
            crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::Symbol),
        )
    })
}

pub(super) fn static_constraint_diagnostic(source: Option<SourceSpan>) -> bray_diagnostics::Diagnostic {
    let mut diagnostic = bray_diagnostics::Diagnostic::new(
        bray_diagnostics::DiagnosticId::new(source.map_or(0, |span| span.start().bytes())),
        bray_diagnostics::DiagnosticKind::CheckingStaticConstraintUnsatisfied,
        bray_diagnostics::SeverityKind::Error,
    )
    .with_note(bray_diagnostics::DiagnosticNote::new(
        bray_diagnostics::DiagnosticNoteKind::MeetStaticConstraints,
    ));

    if let Some(span) = source {
        diagnostic = diagnostic
            .with_primary_span(span)
            .with_label(bray_diagnostics::DiagnosticLabel::primary(
                bray_diagnostics::DiagnosticLabelKind::InvalidConstantExpression,
                span,
            ));
    }

    diagnostic
}
