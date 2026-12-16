use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind, CheckedTemplateKind};
use bray_checker::{
    ConstantChecker, ConstantEvaluationInput, DefaultConstantChecker, resolve_type_expression_template,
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

use super::super::support::{expression_root, imported_constant_definition};
use crate::compilation::Compilation;
use crate::compilation::binder::{binding_query_error, imported_declaration_template};
use crate::compilation::checker::checker_result;
use crate::compilation::constant::call::CompilationConstantCallResolver;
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

    /// Returns the checked symbolic term for one constant definition initializer.
    pub fn symbolic_constant_term(
        &self,
        definition: AnyConstantDefinitionId,
    ) -> Result<Arc<DiagnosticResult<ConstantTermId>>, FactQueryError> {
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
                ConstantDefinition::new(ty, term),
            )));
        }

        if let Some(value) = self.built_in_trait_constant_default(definition, cancellation)? {
            let values = self.semantic_value_store()?;

            let term = values
                .intern_constant_term(ConstantTermData::Value(value))
                .map_err(FactQueryError::SemanticValueStore)?;

            return Ok(DiagnosticResult::without_diagnostics(ConstantDefinitionState::Defined(
                ConstantDefinition::new(values.constant_value_data(value).ty(), term),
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
                AnyConstantDefinitionId::Constant(_) | AnyConstantDefinitionId::TraitFulfillment(_) => {
                    Err(SemanticQueryFailure::contract(
                        SemanticQueryContext::Symbol(definition.into_any()),
                        SemanticQueryViolation::Missing(SemanticDataKind::ConstantDefinition),
                    )
                    .into())
                }
            };
        };

        let term = self.symbolic_constant_term_with_cancellation(key.clone(), cancellation)?;
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let root = expression_root(bound.result().value())?;
        let expressions = self.expression_semantics_with_cancellation(key, cancellation)?;

        let Some(root_type) = expressions.result().value().types().expression(root) else {
            return Err(SemanticQueryFailure::contract(
                SemanticQueryContext::Expression {
                    unit: bound.result().value().key().clone(),
                    expression: root,
                },
                SemanticQueryViolation::Missing(SemanticDataKind::Type),
            )
            .into());
        };

        let diagnostics = term.result().diagnostics().clone();

        let state = if diagnostics.has_errors() {
            ConstantDefinitionState::Error(ErrorConstantDefinition::new(root_type.ty()))
        } else {
            ConstantDefinitionState::Defined(ConstantDefinition::new(root_type.ty(), *term.result().value()))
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

    pub(in crate::compilation) fn symbolic_constant_term_with_cancellation(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<ConstantTermId>>, FactQueryError> {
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

                let context = self.checker_context_for(&key, cancellation)?;

                let semantic_context = semantic_unit_context(context.symbols(), bound.result().value());

                let references = self.symbolic_references(
                    bound.result().value(),
                    semantics.result().value().selections(),
                    bound.result().value().root(),
                )?;

                let resolver = CompilationConstantCallResolver::new(self, cancellation);

                let input = ConstantEvaluationInput::new(
                    semantics.result().value().types(),
                    semantics.result().value().selections(),
                )
                .with_patterns(patterns.result().value())
                .with_references(references)
                .with_call_resolver(&resolver)
                .for_definition();

                let unit = bray_checker::CheckerUnitView::new(bound.result().value(), &semantic_context, &context);

                let checked = checker_result(DefaultConstantChecker.check_constant_term(unit, &input))?;

                let diagnostics = DiagnosticBag::merged_all([
                    semantics.result().diagnostics(),
                    patterns.result().diagnostics(),
                    checked.diagnostics(),
                ]);

                Ok((DiagnosticResult::new(*checked.value(), diagnostics), Box::new([])))
            },
        )
    }

    /// Returns the default of a built-in trait constant, which has no source to evaluate.
    pub(in crate::compilation) fn built_in_trait_constant_default(
        &self,
        definition: AnyConstantDefinitionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<bray_symbols::ConstantValueId>, FactQueryError> {
        let AnyConstantDefinitionId::TraitMember(member) = definition else {
            return Ok(None);
        };

        Ok(bray_checker::built_in_trait_constant_default(
            &self.checker_context(cancellation)?,
            member,
        ))
    }

    pub(in crate::compilation) fn constant_template_key(
        &self,
        definition: AnyConstantDefinitionId,
    ) -> Result<Option<BoundUnitKey>, FactQueryError> {
        self.declared_unit_key(definition.into_any(), BoundUnitKind::ConstantTemplate)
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
