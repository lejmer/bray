use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundUnit, BoundUnitKey, CheckedExpressionTypes,
    CheckedSemanticSelections, MemberTarget, SelectedCallableReference, SelectedOperation, SemanticSelection,
    SemanticSelectionEntry,
};
use bray_checker::check_generic_arguments;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, CallableInstanceData, CallableSignature, CallableSignatureQuery,
    GenericDeclarationTemplateQuery, GenericOwnerId, GenericSubstitutionData, GenericSubstitutionId,
    ImplementationRequirementKey, StaticSymbolId, SymbolQueryRequest, TypeData, TypeId,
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
    path: SyntaxAnchor,
    arguments: Option<SyntaxAnchor>,
    is_callee: bool,
    /// The type that the path has where it stands, unless that is unknown.
    ty: Option<TypeId>,
}

impl ReferenceSite {
    fn span(self) -> SourceSpan {
        self.path.span()
    }
}

/// Returns the generic arguments that are written after a path.
fn written_arguments(path: &BoundExpression) -> Option<SyntaxAnchor> {
    match path {
        BoundExpression::Name(name) => name.generic_argument_list(),
        BoundExpression::MemberAccess(member) => member.generic_argument_list(),
        BoundExpression::TraitQualifiedMember(member) => member.generic_argument_list(),
        _ => None,
    }
}

/// Returns whether an expression names a function of a type or a trait as a value, instead of calling it.
pub(super) fn is_member_callable_value(unit: &BoundUnit, entry: &SemanticSelectionEntry) -> bool {
    matches!(
        entry.selection(),
        SemanticSelection::Operation(SelectedOperation::Member(target)) if target.is_callable_declaration()
    ) && !unit.view().is_callee(entry.expression())
}

/// Selects the declaration that a path stands for as a value.
struct ReferenceSelector<'check, 'context> {
    compilation: &'check Compilation,
    unit: bray_checker::CheckerUnitView<'check, CompilationCheckerContext<'context>>,
    binding_context: &'check CompilationBindingContext<'context>,
    /// The declaration around the unit, whose scope the generic arguments of a path are bound in.
    owner: AnySymbolId,
    cancellation: &'check CancellationToken,
    /// What is wrong with the path.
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

        let mut entries = Vec::new();
        let mut diagnostics = DiagnosticBag::new();
        let mut selector = self.reference_selector(unit, binding_context, cancellation)?;

        for entry in types.entries() {
            let expression = entry.expression();

            let node = bound.view().expression(expression).expect("a checked expression is committed");

            if !matches!(
                node,
                BoundExpression::Name(_) | BoundExpression::MemberAccess(_) | BoundExpression::TraitQualifiedMember(_)
            ) {
                continue;
            }

            let site = ReferenceSite {
                path: node.origin().source_anchor(),
                arguments: written_arguments(node),
                is_callee: bound.view().is_callee(expression),
                ty: types.expression(expression).filter(|ty| !ty.is_recovered()).map(|ty| ty.ty()),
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
            diagnostics = diagnostics.merged(&std::mem::take(&mut selector.diagnostics));
        }

        Ok((entries, diagnostics))
    }

    fn reference_selector<'check, 'context>(
        &'check self,
        unit: bray_checker::CheckerUnitView<'check, CompilationCheckerContext<'context>>,
        binding_context: &'check CompilationBindingContext<'context>,
        cancellation: &'check CancellationToken,
    ) -> Result<ReferenceSelector<'check, 'context>, FactQueryError> {
        Ok(ReferenceSelector {
            compilation: self,
            unit,
            binding_context,
            owner: declared_owner(binding_context, unit.unit().key())?,
            cancellation,
            diagnostics: DiagnosticBag::new(),
        })
    }

    /// Returns the declared type of the function that a member path names as a value. A path with an error has none,
    /// because the selection of the reference reports it.
    pub(super) fn member_function_type(
        &self,
        unit: bray_checker::CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        binding_context: &CompilationBindingContext<'_>,
        path: BoundExpressionId,
        target: &MemberTarget,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let node = unit.view().expression(path).expect("a selected expression is committed");

        let site = ReferenceSite {
            path: node.origin().source_anchor(),
            arguments: written_arguments(node),
            is_callee: false,
            ty: None,
        };

        let mut selector = self.reference_selector(unit, binding_context, cancellation)?;

        let Some((reference, signature)) = selector.member_reference(site, target)? else {
            return Ok(None);
        };

        if selector.diagnostics.has_errors() {
            return Ok(None);
        }

        self.with_declared_clauses(binding_context, signature, reference.callable(), cancellation)
            .map(|signature| Some(signature.callable_type()))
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

        for (expression, node) in view.expressions_in(unit.unit().root()) {
            if let BoundExpression::Name(name) = node
                && let BoundReferenceTarget::Surface(symbol) = name.target()
                && let Some(definition) = CallableDefinitionId::try_new(symbol)
                && !view.is_callee(expression)
            {
                names.push((expression, *name, definition));
            }
        }

        let mut types = Vec::with_capacity(names.len());

        for (expression, name, definition) in names {
            let site = ReferenceSite {
                path: name.origin().source_anchor(),
                arguments: name.generic_argument_list(),
                is_callee: false,
                ty: None,
            };

            let mut selector = self.reference_selector(unit, binding_context, cancellation)?;

            let Some(substitution) = selector.written_substitution(definition.symbol(), site, None)? else {
                continue;
            };

            if selector.diagnostics.has_errors() {
                continue;
            }

            let function = CallableInstanceData::new(definition, substitution);

            types.extend(self.function_type(function, None, cancellation)?.map(|ty| (expression, ty)));
        }

        Ok(types)
    }

    /// Returns the type of a function as a value, with what its declaration says about every call, or nothing when the
    /// declaration has an error. `trait_dispatch` is the requirement whose implementation has the function, if any.
    pub(in crate::compilation) fn function_type(
        &self,
        instance: CallableInstanceData,
        trait_dispatch: Option<ImplementationRequirementKey>,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = context.semantic_values();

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

        let ty = self
            .with_declared_clauses(&context, signature, instance, cancellation)?
            .callable_type();

        let Some(self_context) = context.symbols().enclosing_self_type_context(instance.definition().symbol()) else {
            return Ok(Some(ty));
        };

        let subject = match trait_dispatch {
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
        let Some(substitution) = self.written_substitution(declaration.into(), site, None)? else {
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
        if site.is_callee || site.ty.is_none() {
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
        let Some(arguments) = site.arguments.filter(|_| site.ty.is_some()) else {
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
        let Some(substitution) = self.written_substitution(definition.symbol(), site, None)? else {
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
        let Some((reference, signature)) = self.member_reference(site, target)? else {
            return Ok(None);
        };

        if !self.constraints_hold(site, reference)? {
            return Ok(None);
        }

        self.check_type(site, reference, signature)?;

        Ok(Some(reference))
    }

    /// Returns the function that a member path stands for and its signature, with the generic arguments of the path.
    fn member_reference(
        &mut self,
        site: ReferenceSite,
        target: &MemberTarget,
    ) -> Result<Option<(SelectedCallableReference, CallableSignature)>, FactQueryError> {
        let values = self.binding_context.semantic_values();
        let instance = target.callable_instance().expect("only a member function is a value");
        let symbol = instance.definition().symbol();

        let inherited = match target.trait_dispatch() {
            Some(requirement) => values
                .with_requirement_self(instance.substitution(), requirement)
                .map_err(FactQueryError::SemanticValueStore)?,
            None => instance.substitution(),
        };

        let Some(written) = self.written_substitution(symbol, site, Some(inherited))? else {
            return Ok(None);
        };

        let substitution = substitution_for_owner(values, symbol, [instance.substitution(), written])?;
        let reference = target.callable_reference(CallableInstanceData::new(instance.definition(), substitution));

        let signature = target
            .callable_signature()
            .expect("a member function has its signature")
            .clone()
            .try_map_types(|ty| values.substitute_type(ty, substitution))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(Some((reference, signature)))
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

    /// Checks that a function has the callable type that its context expects. A path or a signature with an error doesn't
    /// show whether it does.
    fn check_type(
        &mut self,
        site: ReferenceSite,
        reference: SelectedCallableReference,
        signature: CallableSignature,
    ) -> Result<(), FactQueryError> {
        let checker_context = self.unit.context();
        let values = self.binding_context.semantic_values();
        let instance = reference.callable();

        let Some(expected) = site.ty.filter(|_| !self.diagnostics.has_errors()) else {
            return Ok(());
        };

        let mut actual = signature;

        // A promise of the function can also limit what a call keeps and changes, so clauses need it too.
        let (is_callable, needs_promises) = match values.type_data(expected) {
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
            && !bray_checker::callable_contract_conversion_is_valid(checker_context, actual.callable_type(), expected)?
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

        if bray_checker::callable_contract_conversion_is_valid(checker_context, actual.callable_type(), expected)? {
            return Ok(());
        }

        let span = site.span();

        let diagnostic = bray_diagnostics::Diagnostic::new(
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
            expected,
        )?))
        .with_arg(bray_diagnostics::DiagnosticArg::actual_type(bray_checker::diagnostic_type(
            checker_context,
            actual.callable_type(),
        )?));

        self.diagnostics.add(
            if bray_checker::conversion_hides_end(checker_context, actual.callable_type(), expected) {
                diagnostic.with_note(bray_diagnostics::DiagnosticNote::new(
                    bray_diagnostics::DiagnosticNoteKind::StateEndInCallableType,
                ))
            } else {
                diagnostic
            },
        );

        Ok(())
    }

    fn written_arguments(&self, list: SyntaxAnchor) -> Vec<GenericArgumentSyntax> {
        list.find_descendant::<GenericArgumentListSyntax>(|anchor| self.compilation.syntax(anchor))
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
        let source = self.compilation.anchor_source(site.path);

        bray_binder::generic_argument_count_diagnostic(source, site.path.text_range(source), expected, actual).map_err(
            |cause| {
                crate::compilation::SemanticQueryFailure::GenericSubstitution {
                    owner: GenericOwnerId::try_new(symbol),
                    cause,
                }
                .into()
            },
        )
    }

    /// Returns the generic arguments that a path is written with, for the declaration's own generic parameters. Returns
    /// `None` when they don't fit. A call can also infer them, so only another use reports missing ones. `inherited` has
    /// the arguments of the type or the trait that a member belongs to.
    fn written_substitution(
        &mut self,
        symbol: AnySymbolId,
        site: ReferenceSite,
        inherited: Option<GenericSubstitutionId>,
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
                    .bind_call_generic_arguments(&arguments, parameters, inherited)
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
