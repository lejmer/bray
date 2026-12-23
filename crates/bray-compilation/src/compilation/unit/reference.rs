use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundUnit, CheckedExpressionTypes,
    CheckedSemanticSelections, MemberTarget, SelectedCallableReference, SelectedOperation, SemanticSelection,
    SemanticSelectionEntry,
};
use bray_checker::check_generic_arguments;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_ir::MirCallableSelection;
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, CallableInstanceData, CallableSignature, CallableSignatureQuery,
    GenericDeclarationTemplateQuery, GenericOwnerId, GenericSubstitutionData, GenericSubstitutionId, StaticSymbolId,
    SymbolQueryRequest, TypeData, TypeId,
};
use bray_syntax::{GenericArgumentListSyntax, GenericArgumentSyntax};

use super::support::unit_contract_failure;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, type_binder};
use crate::compilation::checker::{CompilationCheckerContext, checker_result};
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::operation::call_required_diagnostic;
use crate::compilation::state::Compilation;
use crate::compilation::substitution::substitution_for_owner;
use crate::fact::{CancellationToken, FactQueryError};

/// A path that names a declaration as a value, with the generic arguments that are written after it.
#[derive(Clone, Copy)]
struct ReferenceSite {
    expression: BoundExpressionId,
    path: SyntaxAnchor,
    arguments: Option<SyntaxAnchor>,
    is_callee: bool,
}

impl ReferenceSite {
    fn span(self) -> SourceSpan {
        SourceSpan::new(self.path.source_id(), self.path.range())
    }
}

/// Returns whether an expression names a function of a type or a trait as a value, instead of calling it.
pub(super) fn is_member_callable_value(unit: &BoundUnit, entry: &SemanticSelectionEntry) -> bool {
    matches!(
        entry.selection(),
        SemanticSelection::Operation(SelectedOperation::Member(target)) if target.is_callable_declaration()
    ) && !unit.view().is_callee(entry.expression())
}

/// Selects the declarations that the paths of a unit stand for as values.
struct ReferenceSelector<'check, 'context> {
    compilation: &'check Compilation,
    unit: bray_checker::CheckerUnitView<'check, CompilationCheckerContext<'context>>,
    binding_context: &'check CompilationBindingContext<'context>,
    /// The declaration around the unit, whose scope the generic arguments of a path are bound in.
    owner: AnySymbolId,
    types: &'check CheckedExpressionTypes,
    cancellation: &'check CancellationToken,
    diagnostics: DiagnosticBag,
}

impl Compilation {
    /// Selects the statics and functions that names and member paths stand for as values. A function that is called has its
    /// selection in the call.
    pub(super) fn named_reference_selections(
        &self,
        unit: bray_checker::CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        binding_context: &CompilationBindingContext<'_>,
        types: &CheckedExpressionTypes,
        selections: &CheckedSemanticSelections,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<SemanticSelectionEntry>, DiagnosticBag), FactQueryError> {
        let bound = unit.unit();
        let key = bound.key();

        let owner = binding_context.symbols().symbol_for_key(key.declared_owner()).ok_or_else(|| {
            unit_contract_failure(
                key,
                crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::Symbol),
            )
        })?;

        let mut entries = Vec::new();

        let mut selector = ReferenceSelector {
            compilation: self,
            unit,
            binding_context,
            owner,
            types,
            cancellation,
            diagnostics: DiagnosticBag::new(),
        };

        for entry in types.entries() {
            let expression = entry.expression();

            let node = bound.view().expression(expression).expect("a checked expression is committed");

            let arguments = match node {
                BoundExpression::Name(name) => name.generic_argument_list(),
                BoundExpression::MemberAccess(member) => member.generic_argument_list(),
                BoundExpression::TraitQualifiedMember(member) => member.generic_argument_list(),
                _ => continue,
            };

            let site = ReferenceSite {
                expression,
                path: node.origin().source_anchor().syntax(),
                arguments,
                is_callee: bound.view().is_callee(expression),
            };

            let target = match node {
                BoundExpression::Name(name) => match name.target() {
                    BoundReferenceTarget::Surface(symbol) => Some(symbol),
                    _ => None,
                },
                _ => None,
            };

            let selection = match (target, selections.expression(expression)) {
                (Some(AnySymbolId::Static(declaration)), _) => selector.static_value(site, declaration)?,
                (Some(overload @ AnySymbolId::CallableOverload(_)), _) => {
                    selector.report_overload_value(site, overload)?;

                    None
                }
                (_, Some(SemanticSelection::Operation(SelectedOperation::Member(target))))
                    if !site.is_callee && target.callable_instance().is_some() =>
                {
                    selector
                        .member_callable(site, target)?
                        .map(SemanticSelection::CallableReference)
                }
                (target, _) => match target.and_then(CallableDefinitionId::try_new) {
                    Some(definition) => selector
                        .named_callable(site, definition)?
                        .map(SemanticSelection::CallableReference),
                    None => {
                        // The arguments of a type belong to the type that the path names.
                        if !bound.view().is_compile_time_qualifier(expression, Some(selections)) {
                            selector.report_unexpected_arguments(site)?;
                        }

                        None
                    }
                },
            };

            entries.extend(selection.map(|selection| SemanticSelectionEntry::new(expression, selection)));
        }

        Ok((entries, selector.diagnostics))
    }

    /// Returns the type of a function as a value, with what its declaration says about every call, or nothing when the
    /// declaration has an error.
    pub(in crate::compilation) fn function_type(
        &self,
        selection: &MirCallableSelection,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = context.semantic_values();
        let instance = selection.reference().instance();

        // The check of the declaration reports what is wrong with it.
        let mut reported = DiagnosticBag::new();

        let Some(signature) =
            self.resolve_callable_instance_signature(&context, instance, &KnownConditions::default(), &mut reported)?
        else {
            return Ok(None);
        };

        let ty = self
            .with_declared_clauses(&context, signature, instance, cancellation)?
            .callable_type();

        let Some(self_context) = context.symbols().enclosing_self_type_context(instance.definition().symbol()) else {
            return Ok(Some(ty));
        };

        let subject = match selection.trait_dispatch() {
            Some(requirement) => requirement.subject(),
            None => {
                let declared = values
                    .intern_type(TypeData::ContextualSelf(self_context))
                    .map_err(FactQueryError::SemanticValueStore)?;

                values
                    .substitute_type(self.self_subject(declared, cancellation)?, instance.substitution())
                    .map_err(FactQueryError::SemanticValueStore)?
            }
        };

        values
            .substitute_contextual_self(ty, self_context, subject)
            .map(Some)
            .map_err(FactQueryError::SemanticValueStore)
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
}

impl ReferenceSelector<'_, '_> {
    fn static_value(
        &mut self,
        site: ReferenceSite,
        declaration: StaticSymbolId,
    ) -> Result<Option<SemanticSelection>, FactQueryError> {
        let Some(substitution) = self.written_substitution(declaration.into(), site)? else {
            return Ok(None);
        };

        let (selection, selection_diagnostics) = self.compilation.static_reference_selection(
            declaration,
            substitution,
            self.cancellation,
            self.binding_context,
            Some(site.span()),
        )?;

        self.diagnostics = self.diagnostics.merged(&selection_diagnostics);

        Ok(Some(SemanticSelection::StaticReference(selection)))
    }

    /// Reports the name of an overload that nothing calls, unless its type is already reported as unknown.
    fn report_overload_value(&mut self, site: ReferenceSite, overload: AnySymbolId) -> Result<(), FactQueryError> {
        let is_reported = self.types.expression(site.expression).is_none_or(|ty| ty.is_recovered());

        if site.is_callee || is_reported {
            return Ok(());
        }

        let name = self
            .binding_context
            .member_name(overload)
            .map_err(binding_query_error)?
            .expect("an overload that source names has a name");

        self.diagnostics.add(call_required_diagnostic(
            site.path,
            name,
            bray_diagnostics::DiagnosticNoteKind::NameOverloadedFunction,
        ));

        Ok(())
    }

    /// Reports generic arguments after a path to something that has no generic parameters, such as a field.
    fn report_unexpected_arguments(&mut self, site: ReferenceSite) -> Result<(), FactQueryError> {
        let is_reported = self.types.expression(site.expression).is_none_or(|ty| ty.is_recovered());

        let Some(arguments) = site.arguments.filter(|_| !is_reported) else {
            return Ok(());
        };

        let written = self.written_arguments(arguments).len();
        let diagnostic = self.generic_reference_arity_diagnostic(site, self.owner, 0, written)?;

        self.diagnostics.add(diagnostic);

        Ok(())
    }

    /// Selects the function that a name stands for.
    fn named_callable(
        &mut self,
        site: ReferenceSite,
        definition: CallableDefinitionId,
    ) -> Result<Option<SelectedCallableReference>, FactQueryError> {
        let Some(substitution) = self.written_substitution(definition.symbol(), site)? else {
            return Ok(None);
        };

        let reference = SelectedCallableReference::new(CallableInstanceData::new(definition, substitution));

        if site.is_callee {
            return Ok(Some(reference));
        }

        if !self.constraints_hold(site, reference)? {
            return Ok(None);
        }

        let signature = self.compilation.resolve_callable_instance_signature(
            self.binding_context,
            reference.callable(),
            &KnownConditions::of_unit(self.unit.unit().key()),
            &mut self.diagnostics,
        )?;

        if let Some(signature) = signature {
            self.check_type(site, reference, signature)?;
        }

        Ok(Some(reference))
    }

    /// Selects the function of a type or a trait that a member path stands for, when nothing calls it.
    fn member_callable(
        &mut self,
        site: ReferenceSite,
        target: &MemberTarget,
    ) -> Result<Option<SelectedCallableReference>, FactQueryError> {
        let values = self.binding_context.semantic_values();
        let instance = target.callable_instance().expect("only a member function is a value");
        let symbol = instance.definition().symbol();

        let Some(written) = self.written_substitution(symbol, site)? else {
            return Ok(None);
        };

        let substitution = substitution_for_owner(values, symbol, [instance.substitution(), written])?;
        let reference = target.callable_reference(CallableInstanceData::new(instance.definition(), substitution));

        if !self.constraints_hold(site, reference)? {
            return Ok(None);
        }

        let signature = target
            .callable_signature()
            .expect("a member function has its signature")
            .clone()
            .try_map_types(|ty| values.substitute_type(ty, substitution))
            .map_err(FactQueryError::SemanticValueStore)?;

        self.check_type(site, reference, signature)?;

        Ok(Some(reference))
    }

    /// Checks that the generic arguments of a function that is used as a value meet the function's constraints.
    fn constraints_hold(
        &mut self,
        site: ReferenceSite,
        reference: SelectedCallableReference,
    ) -> Result<bool, FactQueryError> {
        let callable = reference.callable();

        let obligation = bray_symbols::GenericConstraintObligationKey::new(
            GenericOwnerId::try_new(callable.definition().symbol()).expect("callable reference has a generic owner"),
            callable.substitution(),
        );

        let outcome = bray_checker::generic_constraint_outcome(self.unit, obligation, &mut self.diagnostics)
            .map_err(FactQueryError::from)?;

        if !matches!(
            outcome,
            bray_symbols::ProofOutcome::Proven | bray_symbols::ProofOutcome::Recovered
        ) {
            self.diagnostics.add(static_constraint_diagnostic(Some(site.span())));
        }

        Ok(outcome == bray_symbols::ProofOutcome::Proven)
    }

    /// Checks that a function has the callable type that its context expects.
    fn check_type(
        &mut self,
        site: ReferenceSite,
        reference: SelectedCallableReference,
        signature: CallableSignature,
    ) -> Result<(), FactQueryError> {
        let checker_context = self.unit.context();
        let values = self.binding_context.semantic_values();
        let instance = reference.callable();

        let Some(expected) = self
            .types
            .expression(site.expression)
            .filter(|expected| !expected.is_recovered())
        else {
            return Ok(());
        };

        let mut actual = signature;

        // A promise of the function can also limit what a call keeps and changes, so clauses need it too.
        let (is_callable, needs_promises) = match values.type_data(expected.ty()) {
            bray_symbols::TypeData::Callable(callable) => {
                let phases = callable.phase_behaviors();

                (true, phases.promises_execution() || !phases.body().clauses().is_empty())
            }
            _ => (false, false),
        };

        if is_callable {
            actual =
                self.compilation
                    .with_declared_clauses(self.binding_context, actual, instance, self.cancellation)?;
        }

        if needs_promises
            && !bray_checker::callable_contract_conversion_is_valid(
                checker_context,
                actual.callable_type(),
                expected.ty(),
            )?
        {
            let mut promises = self.compilation.callable_declared_execution_promises(
                instance.definition().symbol(),
                &mut self.diagnostics,
                self.cancellation,
            )?;

            if !self.binding_context.is_guard() {
                promises.extend(
                    self.compilation
                        .conditional_execution_promises(instance.definition().callable_symbol(), self.cancellation)?,
                );
            }

            actual = actual
                .with_execution_promises(values, &promises, instance.substitution())
                .map_err(FactQueryError::from)?;
        }

        if bray_checker::callable_contract_conversion_is_valid(checker_context, actual.callable_type(), expected.ty())?
        {
            return Ok(());
        }

        let span = site.span();

        self.diagnostics.add(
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
            .with_arg(bray_diagnostics::DiagnosticArg::actual_type(bray_checker::diagnostic_type(
                checker_context,
                actual.callable_type(),
            )?)),
        );

        Ok(())
    }

    fn written_arguments(&self, list: SyntaxAnchor) -> Vec<GenericArgumentSyntax> {
        list.find_descendant::<GenericArgumentListSyntax>(self.compilation.syntax_tree())
            .unwrap_or_else(|| panic!("bound generic arguments {list:?} are in the syntax tree"))
            .generic_arguments()
            .collect()
    }

    fn generic_reference_arity_diagnostic(
        &self,
        site: ReferenceSite,
        symbol: AnySymbolId,
        expected: usize,
        actual: usize,
    ) -> Result<bray_diagnostics::Diagnostic, FactQueryError> {
        let Some(source) = self.compilation.syntax_source(site.path.source_id()) else {
            panic!("bound reference {:?} must belong to a compilation source", site.path);
        };

        bray_binder::generic_argument_count_diagnostic(source, site.path.range(), expected, actual).map_err(|cause| {
            crate::compilation::SemanticQueryFailure::GenericSubstitution {
                owner: GenericOwnerId::try_new(symbol),
                cause,
            }
            .into()
        })
    }

    /// Returns the generic arguments that a path is written with, for the declaration's own generic parameters. Returns
    /// `None` when they don't fit. A call can also infer them, so only another use reports missing ones.
    fn written_substitution(
        &mut self,
        symbol: AnySymbolId,
        site: ReferenceSite,
    ) -> Result<Option<GenericSubstitutionId>, FactQueryError> {
        let generic_owner = GenericOwnerId::try_new(symbol).ok_or_else(|| {
            crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::Symbol(symbol),
                crate::compilation::SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: crate::compilation::SemanticSymbolCategory::GenericOwner,
                    actual: symbol.kind(),
                },
            )
        })?;

        let declaration = self
            .binding_context
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(generic_owner))
            .map_err(binding_query_error)?;

        self.diagnostics = self.diagnostics.merged(declaration.diagnostics());

        let parameters = declaration.value().parameters();

        let resolved = match site.arguments {
            Some(anchor) => {
                let arguments = self.written_arguments(anchor);

                if arguments.len() != parameters.len() {
                    let diagnostic =
                        self.generic_reference_arity_diagnostic(site, symbol, parameters.len(), arguments.len())?;

                    self.diagnostics.add(diagnostic);

                    return Ok(None);
                }

                let bound_arguments = type_binder(self.binding_context, self.owner)
                    .map_err(binding_query_error)?
                    .bind_call_generic_arguments(&arguments, parameters)
                    .map_err(binding_query_error)?;

                let (bound_arguments, argument_diagnostics) = bound_arguments.into_parts();

                self.diagnostics = self.diagnostics.merged(&argument_diagnostics);

                let resolved = checker_result(check_generic_arguments(self.unit, &bound_arguments))?;

                let (resolved, resolution_diagnostics) = resolved.into_parts();

                self.diagnostics = self.diagnostics.merged(&resolution_diagnostics);

                let Some(resolved) = resolved else {
                    return Ok(None);
                };

                resolved
            }
            None if parameters.is_empty() => Vec::new(),
            None => {
                if !site.is_callee {
                    let diagnostic = self.generic_reference_arity_diagnostic(site, symbol, parameters.len(), 0)?;

                    self.diagnostics.add(diagnostic);
                }

                return Ok(None);
            }
        };

        let substitution =
            GenericSubstitutionData::try_new(generic_owner, parameters.iter().copied(), resolved).map_err(|cause| {
                crate::compilation::SemanticQueryFailure::GenericSubstitution { owner: Some(generic_owner), cause }
            })?;

        self.binding_context
            .semantic_values()
            .intern_generic_substitution(substitution)
            .map(Some)
            .map_err(FactQueryError::SemanticValueStore)
    }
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
