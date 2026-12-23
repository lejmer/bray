use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{
    BoundExpression, BoundUnit, BoundUnitKey, BoundUnitKind, CheckedExpressionSemantics, CheckedTemplateKind,
    SemanticSelection,
};
use bray_checker::{
    ConstantChecker, ConstantForm, ConstantTermInput, DefaultConstantChecker, resolve_type_expression_template,
    semantic_unit_context,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    AnyConstantDefinitionId, AnySymbolId, CallableDefinitionId, ConstantDeclaredTypeQuery, ConstantDefinition,
    ConstantDefinitionQuery, ConstantDefinitionState, ConstantTermData, ConstantTermId, ErrorConstantDefinition,
    GenericConstParameterDeclaredTypeQuery, SymbolQueryRequest, TraitConstantFulfillmentDeclaredTypeQuery,
    TraitConstantFulfillmentDefinitionQuery, TraitConstantMemberDeclaredTypeQuery, TraitConstantMemberDefinitionQuery,
    TypeId,
};

use super::super::support::imported_constant_definition;
use crate::compilation::Compilation;
use crate::compilation::binder::{binding_query_error, imported_declaration_template};
use crate::compilation::checker::checker_result;
use crate::compilation::constant::call::CompilationConstantCallResolver;
use crate::compilation::generic_constraint::selected_callables;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult};

impl Compilation {
    /// Returns the semantic definition state of one constant declaration.
    pub fn constant_definition(
        &self,
        definition: AnyConstantDefinitionId,
    ) -> Result<Arc<DiagnosticResult<ConstantDefinitionState>>, FactQueryError> {
        self.constant_definition_with_cancellation(definition, &self.state.cancellation)
    }

    pub(in crate::compilation) fn constant_definition_with_cancellation(
        &self,
        definition: AnyConstantDefinitionId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<ConstantDefinitionState>>, FactQueryError> {
        let binding_context = self.binding_context(cancellation)?;

        match definition {
            AnyConstantDefinitionId::Constant(owner) => binding_context
                .resolve_symbol_query(SymbolQueryRequest::<ConstantDefinitionQuery>::new(owner))
                .map_err(binding_query_error),
            AnyConstantDefinitionId::TraitMember(owner) => binding_context
                .resolve_symbol_query(SymbolQueryRequest::<TraitConstantMemberDefinitionQuery>::new(owner))
                .map_err(binding_query_error),
            AnyConstantDefinitionId::TraitFulfillment(owner) => binding_context
                .resolve_symbol_query(SymbolQueryRequest::<TraitConstantFulfillmentDefinitionQuery>::new(owner))
                .map_err(binding_query_error),
        }
    }

    /// Returns the checked symbolic term for one constant definition initializer, or `None` when no term expresses it.
    pub fn symbolic_constant_term(
        &self,
        definition: AnyConstantDefinitionId,
    ) -> Result<Arc<DiagnosticResult<Option<ConstantTermId>>>, FactQueryError> {
        let key = self.constant_template_key(definition)?.ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(definition.into_any()),
                SemanticQueryViolation::Missing(SemanticDataKind::BoundUnit),
            )
        })?;

        let published = self.symbolic_constant_term_with_cancellation(key, &self.state.cancellation)?;

        Ok(Arc::clone(published.result()))
    }

    pub(in crate::compilation) fn compute_constant_definition(
        &self,
        definition: AnyConstantDefinitionId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ConstantDefinitionState>, FactQueryError> {
        if let Some(value) = self.target_constant_value(definition)? {
            let values = self.semantic_value_store()?;

            let ty = values.constant_value_data(value).ty();

            let term = values
                .intern_constant_term(ConstantTermData::Value(value))
                .map_err(FactQueryError::SemanticValueStore)?;

            return Ok(DiagnosticResult::without_diagnostics(ConstantDefinitionState::Defined(
                ConstantDefinition::new(ty, Some(term)),
            )));
        }

        let Some(key) = self.constant_template_key(definition)? else {
            let binding_context = self.binding_context(cancellation)?;

            let imported = binding_context
                .imported_semantic_address(definition.into_any())
                .map_err(binding_query_error)?;

            if let Some(address) = imported {
                let result =
                    imported_declaration_template(&binding_context, address, CheckedTemplateKind::ConstantDefinition)
                        .map_err(binding_query_error)?;

                let mut diagnostics = result.diagnostics().clone();

                if result.value().is_none() && diagnostics.has_errors() {
                    let declared =
                        self.declared_constant_type(&binding_context, definition.into_any(), cancellation)?;

                    diagnostics = diagnostics.merged(declared.diagnostics());

                    let ty = declared.value().ok_or_else(|| {
                        SemanticQueryFailure::contract(
                            SemanticQueryContext::Symbol(definition.into_any()),
                            SemanticQueryViolation::Missing(SemanticDataKind::Type),
                        )
                    })?;

                    return Ok(DiagnosticResult::new(
                        ConstantDefinitionState::Error(ErrorConstantDefinition::new(ty)),
                        diagnostics,
                    ));
                }

                let state = imported_constant_definition(definition, result.value().as_ref())?;

                return Ok(DiagnosticResult::new(state, diagnostics));
            }

            return match definition {
                AnyConstantDefinitionId::TraitMember(_) => {
                    Ok(DiagnosticResult::without_diagnostics(ConstantDefinitionState::Required))
                }
                // A constant without a value is a syntax error already.
                AnyConstantDefinitionId::Constant(_) | AnyConstantDefinitionId::TraitFulfillment(_) => {
                    let declared =
                        self.declared_constant_type(&binding_context, definition.into_any(), cancellation)?;

                    let ty = match declared.value() {
                        Some(ty) => *ty,
                        None => self.semantic_value_store()?.intern_type(bray_symbols::TypeData::Error)?,
                    };

                    Ok(DiagnosticResult::new(
                        ConstantDefinitionState::Error(ErrorConstantDefinition::new(ty)),
                        declared.diagnostics().clone(),
                    ))
                }
            };
        };

        let term = self.symbolic_constant_term_with_cancellation(key.clone(), cancellation)?;
        let ty = self.initializer_type(&key, cancellation)?;

        let mut diagnostics = term.result().diagnostics().clone();

        // Building the template checks the code of an initializer that no term expresses.
        if term.result().value().is_none() && !diagnostics.has_errors() {
            let template = self.constant_body_template(key, cancellation)?;

            diagnostics = diagnostics.merged(template.result().diagnostics());
        }

        let state = if diagnostics.has_errors() {
            ConstantDefinitionState::Error(ErrorConstantDefinition::new(ty))
        } else {
            ConstantDefinitionState::Defined(ConstantDefinition::new(ty, *term.result().value()))
        };

        Ok(DiagnosticResult::new(state, diagnostics))
    }

    /// Returns the type that a constant or a generic constant parameter declares, or `None` when it has errors.
    pub(in crate::compilation) fn declared_constant_type(
        &self,
        binding_context: &crate::compilation::binder::CompilationBindingContext<'_>,
        constant: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<TypeId>>, FactQueryError> {
        let template = match constant {
            AnySymbolId::Constant(owner) => {
                binding_context.resolve_symbol_query(SymbolQueryRequest::<ConstantDeclaredTypeQuery>::new(owner))
            }
            AnySymbolId::TraitConstantMember(owner) => binding_context
                .resolve_symbol_query(SymbolQueryRequest::<TraitConstantMemberDeclaredTypeQuery>::new(owner)),
            AnySymbolId::TraitConstantFulfillment(owner) => {
                binding_context
                    .resolve_symbol_query(SymbolQueryRequest::<TraitConstantFulfillmentDeclaredTypeQuery>::new(owner))
            }
            AnySymbolId::GenericConstParameter(owner) => binding_context
                .resolve_symbol_query(SymbolQueryRequest::<GenericConstParameterDeclaredTypeQuery>::new(owner)),
            other => panic!("{other:?} declares no constant"),
        }
        .map_err(binding_query_error)?;

        let constants =
            self.checked_constant_terms_for_templates_with_cancellation([template.value()], cancellation)?;

        let ty = resolve_type_expression_template(self.semantic_value_store()?, template.value(), constants.value());

        Ok(DiagnosticResult::new(
            ty,
            template.diagnostics().merged(constants.diagnostics()),
        ))
    }

    /// Whether the value of an expression depends on the generic arguments of the declaration around it. `terms` are the
    /// terms of the constants that the expression names.
    fn depends_on_arguments(
        &self,
        bound: &BoundUnit,
        semantics: &CheckedExpressionSemantics,
        terms: &[ConstantTermId],
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        if terms.iter().any(|term| !values.constant_term_is_closed(*term)) {
            return Ok(true);
        }

        // The value of a lambda expression or of a named function keeps the generic arguments that it runs with.
        for (expression, node) in bound.tree().expressions() {
            let is_open = match (node, semantics.selections().expression(expression)) {
                (BoundExpression::AnonymousCallable(lambda), _) => {
                    let code = self.constant_code(lambda.unit(), cancellation)?;

                    code.subject.is_some() || !values.substitution_is_concrete(code.substitution)
                }
                (_, Some(SemanticSelection::CallableReference(reference))) => {
                    !values.substitution_is_concrete(reference.callable().substitution())
                        || reference
                            .trait_dispatch()
                            .is_some_and(|requirement| !values.type_is_concrete(requirement.subject()))
                }
                _ => false,
            };

            if is_open {
                return Ok(true);
            }
        }

        Ok(bound.tree().expressions().any(|(expression, _)| {
            let has_open_type = semantics
                .types()
                .expression(expression)
                .is_some_and(|ty| !values.type_is_concrete(ty.ty()));

            let runs_open_callable = semantics.selections().expression(expression).is_some_and(|selection| {
                selected_callables(selection).iter().any(|(callable, requirement)| {
                    !values.substitution_is_concrete(callable.substitution())
                        || requirement.is_some_and(|requirement| !values.type_is_concrete(requirement.subject()))
                })
            });

            has_open_type || runs_open_callable
        }))
    }

    /// Returns the checked term of an initializer or of a constant expression in a type or a block.
    ///
    /// It has no term when its value can only come from running its template. The type or the code around an expression
    /// needs a term to wait for a generic argument, so such an expression has its code as the term.
    pub(in crate::compilation) fn symbolic_constant_term_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<Option<ConstantTermId>>>, FactQueryError> {
        if !matches!(key.kind(), BoundUnitKind::ConstantTemplate | BoundUnitKind::EmbeddedConstant) {
            return Err(SemanticQueryFailure::contract(
                SemanticQueryContext::Unit(key),
                SemanticQueryViolation::Unsupported(SemanticDataKind::ConstantTerm),
            )
            .into());
        }

        self.unit_query(
            &self.state.symbolic_constant_terms,
            CompilationFactKey::SymbolicConstantTerm(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

                let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

                let patterns = self.patterns_with_cancellation(key.clone(), cancellation)?;

                let (references, reference_diagnostics) = self.symbolic_references(
                    bound.result().value(),
                    semantics.result().value().selections(),
                    bound.result().value().root(),
                    cancellation,
                )?;

                let diagnostics = DiagnosticBag::merged_all([
                    bound.result().diagnostics(),
                    semantics.result().diagnostics(),
                    patterns.result().diagnostics(),
                    &reference_diagnostics,
                ]);

                let failed = |diagnostics| {
                    let ty = self.initializer_type(&key, cancellation)?;

                    let term = self
                        .semantic_value_store()?
                        .intern_constant_term(ConstantTermData::Value(self.error_constant(ty)?.value()))
                        .map_err(FactQueryError::SemanticValueStore)?;

                    Ok((DiagnosticResult::new(Some(term), diagnostics), Box::default()))
                };

                // Evaluating an expression with an error would only report that error again in other words.
                if diagnostics.has_errors() {
                    return failed(diagnostics);
                }

                let context = self.checker_context_for(&key, cancellation)?;

                let semantic_context = semantic_unit_context(context.symbols(), bound.result().value());

                let resolver = CompilationConstantCallResolver::new(self, cancellation);
                let terms = references.iter().map(|(_, term)| *term).collect::<Vec<_>>();

                let input =
                    ConstantTermInput::new(semantics.result().value().types(), semantics.result().value().selections())
                        .with_result_type(self.initializer_type(&key, cancellation)?)
                        .with_references(references)
                        .with_call_resolver(&resolver);

                let input = if key.is_static_initializer() {
                    input
                } else {
                    input.for_definition()
                };

                let unit = bray_checker::CheckerUnitView::new(bound.result().value(), &semantic_context, &context);

                let checked = checker_result(DefaultConstantChecker.check_constant_term(unit, &input))?;

                let (term, term_diagnostics) = checked.into_parts();

                let diagnostics = diagnostics.merged(&term_diagnostics);

                let term = match term {
                    ConstantForm::Term(term) => Some(term),
                    ConstantForm::Code(_)
                        if key.kind() == BoundUnitKind::EmbeddedConstant
                            && self.depends_on_arguments(
                                bound.result().value(),
                                semantics.result().value(),
                                &terms,
                                cancellation,
                            )? =>
                    {
                        let code = ConstantTermData::Code(self.constant_code(&key, cancellation)?);

                        Some(
                            self.semantic_value_store()?
                                .intern_constant_term(code)
                                .map_err(FactQueryError::SemanticValueStore)?,
                        )
                    }
                    ConstantForm::Code(_) => None,
                };

                Ok((DiagnosticResult::new(term, diagnostics), Box::default()))
            },
        )
    }

    pub(in crate::compilation) fn constant_template_key(
        &self,
        definition: AnyConstantDefinitionId,
    ) -> Result<Option<BoundUnitKey>, FactQueryError> {
        match self.declared_unit_key(definition.into_any(), BoundUnitKind::ConstantTemplate)? {
            Some(key) => Ok(Some(key)),
            None => self.built_in_constant_template_key(definition),
        }
    }

    /// Returns the unit of a built-in constant's initializer, which lies in the constant's catalog syntax.
    fn built_in_constant_template_key(
        &self,
        definition: AnyConstantDefinitionId,
    ) -> Result<Option<BoundUnitKey>, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let symbol = definition.into_any();

        let Some(declaration) = symbols.compiler_known_provider().declaration_semantics_for_symbol(symbol) else {
            return Ok(None);
        };

        let fragment = self
            .syntax_tree()
            .generated_shared()
            .fragment(declaration.surface().source_id())
            .expect("the syntax tree resolves every built-in declaration");

        let mut initializer = None;

        bray_syntax::walk_direct_child_nodes(&fragment.root(), |child| {
            if child.kind() == bray_syntax::SyntaxKind::Expression {
                initializer = Some(bray_declarations::SyntaxAnchor::from_node(&child));

                return bray_syntax::SyntaxWalkControl::Stop;
            }

            bray_syntax::SyntaxWalkControl::Continue
        });

        let Some(initializer) = initializer else {
            return Ok(None);
        };

        let owner = symbols
            .symbol_key(symbol)
            .expect("a built-in constant has a symbol key")
            .clone();

        Ok(BoundUnitKey::constant_template(
            owner,
            bray_bound_tree::BoundSourceAnchor::new(initializer, fragment.source().version()),
        ))
    }

    pub(in crate::compilation) fn constant_definition_span(
        &self,
        definition: AnyConstantDefinitionId,
    ) -> Result<Option<SourceSpan>, FactQueryError> {
        let symbols = self.symbol_graph()?;

        let Some(declaration) = symbols
            .symbol_key(definition.into_any())
            .and_then(bray_symbols::SymbolKey::source_declaration_id)
        else {
            return Ok(None);
        };

        let source_graph = self.product_source_graph()?;

        let record = source_graph.declarations().declaration(declaration).ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(definition.into_any()),
                SemanticQueryViolation::Missing(SemanticDataKind::SourceAnchor),
            )
        })?;

        let anchor = record.syntax_anchor();

        Ok(Some(SourceSpan::new(anchor.source_id(), anchor.range())))
    }

    pub(in crate::compilation) fn callable_body_key(
        &self,
        definition: CallableDefinitionId,
    ) -> Result<Option<BoundUnitKey>, FactQueryError> {
        self.declared_unit_key(definition.callable_symbol().into_any(), BoundUnitKind::CallableBody)
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;

    use crate::test_support::{compilation, diagnostic_kinds};

    #[test]
    fn code_that_uses_a_constant_with_an_unknown_type_reports_only_that_type() {
        for source in [
            "const MASK: Missing = 2;\nconst OTHER: u32 = MASK;\n",
            "const MASK: Missing? = 2;\nfunc is_absent() -> bool { return MASK matches none; }\n",
        ] {
            let compilation = compilation(&format!("module app;\n{source}"));

            assert_eq!(
                diagnostic_kinds(compilation.check_diagnostics()),
                [DiagnosticKind::BindingUnresolvedName],
                "{source}"
            );
        }
    }
}
