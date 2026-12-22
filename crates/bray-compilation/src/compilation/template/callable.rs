use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{
    BoundReferenceTarget, BoundUnitKey, BoundUnitRoot, CheckedTemplate, CheckedTemplateInputKind, CheckedTemplateKind,
};
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{CallableDefinitionId, CallableSignatureQuery, SymbolQueryRequest};

use super::SourceTemplate;
use crate::compilation::{Compilation, binder::binding_query_error};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError, PublishedUnitResult};

/// Returns the template alone, without the code that its nodes come from.
pub(in crate::compilation) fn template_result(
    built: &DiagnosticResult<Option<SourceTemplate>>,
) -> DiagnosticResult<Option<CheckedTemplate>> {
    // The copy shares the operation graph.
    let template = built.value().as_ref().map(|built| built.template.clone());

    DiagnosticResult::new(template, built.diagnostics().clone())
}

impl Compilation {
    pub(in crate::compilation) fn constant_predicate_template(
        &self,
        predicate: bray_symbols::PredicateDefinitionSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<bray_diagnostics::DiagnosticResult<Option<bray_bound_tree::CheckedTemplate>>, FactQueryError> {
        let definition = self.predicate_definition_with_cancellation(predicate, cancellation)?;

        if !matches!(definition.value(), bray_symbols::PredicateDefinitionState::Defined(_)) {
            return Ok(bray_diagnostics::DiagnosticResult::new(None, definition.diagnostics().clone()));
        }

        if let Some(key) = self.predicate_definition_key(predicate)? {
            let template = self.constant_body_template(key, cancellation)?;

            return Ok(template_result(template.result()));
        }

        let context = self.binding_context(cancellation)?;

        let address = context
            .imported_semantic_address(predicate.into_any())
            .map_err(binding_query_error)?
            .expect("defined non-source predicate retains its imported semantic address");

        let template = crate::compilation::binder::imported_declaration_template(
            &context,
            address,
            CheckedTemplateKind::PredicateDefinition,
        )
        .map_err(binding_query_error)?;

        Ok(template.map(|template| template.map(|template| template.template().clone())))
    }

    pub(in crate::compilation) fn constant_body_template(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Arc<PublishedUnitResult<Option<SourceTemplate>>>, FactQueryError> {
        self.unit_query(
            &self.state.constant_body_templates,
            CompilationFactKey::ConstantBodyTemplate(key.clone()),
            key.clone(),
            cancellation,
            |cancellation| {
                if key.kind() == bray_bound_tree::BoundUnitKind::RuntimeDefault {
                    let inputs = self.default_template_inputs(&key, cancellation)?;

                    let template = self.checked_source_template(
                        key.clone(),
                        CheckedTemplateKind::RuntimeDefault,
                        key.source().syntax(),
                        inputs,
                        cancellation,
                    )?;

                    return Ok((template, Box::new([])));
                }

                if matches!(
                    key.kind(),
                    bray_bound_tree::BoundUnitKind::ConstantTemplate | bray_bound_tree::BoundUnitKind::EmbeddedConstant
                ) {
                    let symbols = self.symbol_graph()?;

                    let owner = symbols
                        .symbol_for_key(key.declared_owner())
                        .expect("an initializer has its declaration");

                    // An expression in a type or a block runs only when it needs no generic argument.
                    let inputs = if key.kind() == bray_bound_tree::BoundUnitKind::EmbeddedConstant {
                        Vec::new()
                    } else {
                        let parameters = crate::compilation::binder::visible_generic_parameters(symbols, owner);

                        super::generic_template_inputs(self, parameters)?
                    };

                    let template = self.checked_source_template(
                        key.clone(),
                        CheckedTemplateKind::ConstantDefinition,
                        key.source().syntax(),
                        inputs,
                        cancellation,
                    )?;

                    return Ok((template, Box::new([])));
                }

                // Only a `const` body can be unfolded, so no other body has a template.
                if !self.unit_requires_constant_evaluation(&key, cancellation)? {
                    return Ok((bray_diagnostics::DiagnosticResult::without_diagnostics(None), Box::new([])));
                }

                let inputs = self.constant_body_inputs(&key, cancellation)?;

                let kind = if key.kind() == bray_bound_tree::BoundUnitKind::PredicateDefinition {
                    let owner = self
                        .symbol_graph()?
                        .symbol_for_key(key.declared_owner())
                        .expect("predicate unit retains its owner");

                    let predicate = bray_symbols::PredicateDefinitionSymbolId::try_from_any(owner)
                        .expect("predicate unit has a predicate declaration");

                    let definition = self.predicate_definition_with_cancellation(predicate, cancellation)?;

                    if definition.diagnostics().has_errors() {
                        return Ok((
                            bray_diagnostics::DiagnosticResult::new(None, definition.diagnostics().clone()),
                            Box::new([]),
                        ));
                    }

                    let bray_symbols::PredicateDefinitionState::Defined(_) = definition.value() else {
                        panic!("constant predicate invocation retains its checked definition");
                    };

                    CheckedTemplateKind::PredicateDefinition
                } else {
                    CheckedTemplateKind::ConstantCallableBody
                };

                let template =
                    self.checked_source_template(key.clone(), kind, key.source().syntax(), inputs, cancellation)?;

                Ok((template, Box::new([])))
            },
        )
    }

    pub(in crate::compilation) fn constant_body_inputs(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<super::SourceTemplateInput>, FactQueryError> {
        let symbols = self.symbol_graph()?;

        let owner = symbols
            .symbol_for_key(key.declared_owner())
            .expect("const body retains its lexical owner");

        let parameters = crate::compilation::binder::visible_generic_parameters(symbols, owner);

        if key.kind() == bray_bound_tree::BoundUnitKind::PredicateDefinition {
            let predicate = bray_symbols::PredicateDefinitionSymbolId::try_from_any(owner)
                .expect("predicate body retains its declaration");

            let context = self.binding_context(cancellation)?;

            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::PredicateSignatureTemplateQuery>::new(
                    predicate,
                ))
                .map_err(binding_query_error)?;

            return super::predicate_template_inputs(self, signature.value(), parameters);
        }

        if key.kind() != bray_bound_tree::BoundUnitKind::AnonymousCallable {
            let definition =
                CallableDefinitionId::try_new(owner).expect("declared const body retains its callable identity");

            let context = self.binding_context(cancellation)?;

            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(definition.callable_symbol()))
                .map_err(binding_query_error)?;

            return super::callable_template_inputs(self, signature.value(), parameters);
        }

        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

        let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

        let template = declared
            .result()
            .value()
            .callable_type()
            .expect("anonymous const body retains its callable type");

        let ty = super::resolved_input_type(self, template)?;
        let data = self.semantic_value_store()?.type_data(ty);

        let bray_symbols::TypeData::Callable(callable_type) = data else {
            panic!("anonymous const body has a callable type");
        };

        let BoundUnitRoot::AnonymousCallable { callable, .. } = bound.result().value().root() else {
            panic!("anonymous const body retains its callable root");
        };

        let callable = bound
            .result()
            .value()
            .local_symbols()
            .anonymous_callable(callable)
            .expect("anonymous const body retains its parameters");

        let mut inputs = callable
            .parameters()
            .iter()
            .zip(callable_type.parameters())
            .enumerate()
            .map(|(ordinal, (parameter, ty))| {
                super::SourceTemplateInput::new(
                    CheckedTemplateInputKind::Parameter(bray_symbols::SymbolOrdinal::new(
                        u32::try_from(ordinal).expect("parameter ordinal fits u32"),
                    )),
                    Some(BoundReferenceTarget::Local((*parameter).into())),
                    ty.ty(),
                )
            })
            .collect::<Vec<_>>();

        inputs.extend(super::generic_template_inputs(self, parameters)?);

        Ok(inputs)
    }
}
