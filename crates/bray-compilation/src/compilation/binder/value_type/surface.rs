use crate::compilation::binder::BindingQueryResult;
use std::sync::Arc;

use bray_binder::{BindingQueryContext, BindingQueryError, SymbolQueryProvider};
use bray_bound_tree::{
    BoundReferenceTarget, BoundUnitKind, BoundUnitRoot, DeclaredValueTypeConstraintKind, DeclaredValueTypeTerm,
};
use bray_checker::resolve_type_expression_template;
use bray_compiler_known::RepresentationRole;
use bray_symbols::{
    AnyLocalSymbolId, AnySymbolId, CallableParameterSymbolId, CallableSignatureQuery, CallableSignatureTemplate,
    CallableSymbolId, ConstantDeclaredTypeQuery, ConstantExpressionExpectedType, ConstantExpressionOccurrenceKey,
    ConstantSymbolId, GenericArgumentTemplate, GenericConstParameterDeclaredTypeQuery, GenericParameterSymbolId,
    ImplementationSubjectQuery, LocalConstantSymbolId, LocalScopeBoundary, NamedTypeSymbolId,
    PredicateDefinitionSymbolId, PredicateSignatureTemplateQuery, StaticDeclaredTypeQuery, StructFieldTypeQuery,
    SymbolProvider, SymbolQueryRequest, TraitConstantFulfillmentDeclaredTypeQuery,
    TraitConstantMemberDeclaredTypeQuery, TypeExpressionTemplate, UnionPayloadFieldTypeQuery,
};
use bray_syntax::{ConstantDeclarationSyntax, LambdaExpressionSyntax, StaticDeclarationSyntax, syntax_node_view};
use bray_target::TargetPropertyKind;

use super::super::symbol::{binder_error, type_binder, visible_generic_const_parameters};
use super::super::{CompilationBindingContext, semantic_contract_binding_error as binding_contract};
use super::templates::{DeclaredValueTypeBinding, local_value};
use crate::compilation::substitution::contextual_self_type;
use crate::compilation::trait_refinement::{enclosing_refinement, type_inside_refinement};
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryViolation, SemanticSymbolCategory};

impl DeclaredValueTypeBinding<'_> {
    pub(super) fn bind_visible_generic_const_parameters(&mut self) -> BindingQueryResult<()> {
        for parameter in visible_generic_const_parameters(self.context.symbols(), self.owner) {
            self.check_cancellation()?;

            let result = self
                .context
                .resolve_symbol_query(SymbolQueryRequest::<GenericConstParameterDeclaredTypeQuery>::new(parameter))?;

            self.add_evidence(surface_value(parameter.into()), owned_template(result.value()));
        }

        Ok(())
    }

    pub(super) fn bind_unit_surface(&mut self) -> BindingQueryResult<()> {
        match self.unit.key().kind() {
            BoundUnitKind::CallableBody => self.bind_callable_surface(self.owner, true),
            BoundUnitKind::AnonymousCallable => self.bind_anonymous_callable_surface(),
            BoundUnitKind::RuntimeDefault => self.bind_runtime_default_surface(),
            BoundUnitKind::ConstantTemplate => self.bind_constant_surface(),
            BoundUnitKind::EmbeddedConstant => self.bind_embedded_constant_surface(),
            BoundUnitKind::PredicateDefinition => self.bind_predicate_surface(),
            BoundUnitKind::Constraint => Ok(()),
            BoundUnitKind::ContractClause => self.bind_contract_surface(),
            BoundUnitKind::TargetGate => self.bind_target_gate_surface(),
        }
    }

    fn bind_callable_surface(
        &mut self,
        owner: AnySymbolId,
        supplies_result_expectation: bool,
    ) -> BindingQueryResult<()> {
        let callable = CallableSymbolId::try_from_any(owner).ok_or_else(|| {
            binding_contract(
                SemanticQueryContext::Symbol(owner),
                SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: SemanticSymbolCategory::Callable,
                    actual: owner.kind(),
                },
            )
        })?;

        let result = self
            .context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))?;

        let signature = result.value();

        if let Some(receiver) = signature.receiver() {
            let implementation = self
                .context
                .symbols()
                .containing_symbol(owner)
                .and_then(bray_symbols::ImplementationSymbolId::try_from_any);

            let receiver_type = match implementation {
                Some(implementation) => self.implementation_subject_type(implementation)?,
                None => {
                    let receiver_type = self.context.semantic_values().type_data(receiver.ty());

                    match receiver_type {
                        bray_symbols::TypeData::ContextualSelf(
                            context @ bray_symbols::SelfTypeContext::NamedType(_),
                        ) => TypeExpressionTemplate::Resolved(
                            contextual_self_type(self.context, *context).map_err(super::super::symbol::binder_error)?,
                        ),
                        bray_symbols::TypeData::ContextualSelf(bray_symbols::SelfTypeContext::Implementation(
                            implementation,
                        )) => self.implementation_subject_type(*implementation)?,
                        _ => TypeExpressionTemplate::Resolved(receiver.ty()),
                    }
                }
            };

            self.add_evidence(surface_value(receiver.parameter().into()), receiver_type);
        }

        for (parameter, ty) in callable_parameter_templates(self.context, signature)? {
            let ty = self.body_type(owner, &ty)?;

            self.add_evidence(surface_value(parameter.into()), ty);
        }

        if supplies_result_expectation {
            self.callable_result = Some(self.body_type(owner, signature.result())?);
        }

        Ok(())
    }

    fn body_type(
        &mut self,
        owner: AnySymbolId,
        result: &TypeExpressionTemplate,
    ) -> BindingQueryResult<TypeExpressionTemplate> {
        let TypeExpressionTemplate::Resolved(ty) = result else {
            return Ok(owned_template(result));
        };

        if let Some(implementation) = self
            .context
            .symbols()
            .containing_symbol(owner)
            .and_then(bray_symbols::ImplementationSymbolId::try_from_any)
        {
            let subject = self.implementation_subject_type(implementation)?;

            if let TypeExpressionTemplate::Resolved(subject) = subject {
                return Ok(self
                    .context
                    .semantic_values()
                    .substitute_contextual_self(
                        *ty,
                        bray_symbols::SelfTypeContext::Implementation(implementation),
                        subject,
                    )
                    .map(TypeExpressionTemplate::Resolved)
                    .unwrap_or_else(|error| {
                        panic!("body_type must satisfy its checked construction contract: {error:?}")
                    }));
            }
        }

        if let Some(definition) = self
            .context
            .symbols()
            .containing_symbol(owner)
            .and_then(NamedTypeSymbolId::try_from_any)
        {
            let self_ty = contextual_self_type(self.context, bray_symbols::SelfTypeContext::NamedType(definition))
                .map_err(super::super::symbol::binder_error)?;

            let self_data = self.context.semantic_values().type_data(self_ty);

            let bray_symbols::TypeData::Named { substitution, .. } = self_data else {
                return Err(binding_contract(
                    SemanticQueryContext::Type(self_ty),
                    SemanticQueryViolation::Missing(SemanticDataKind::GenericSubstitution),
                ));
            };

            let result = self
                .context
                .semantic_values()
                .substitute_type(*ty, *substitution)
                .unwrap_or_else(|error| panic!("semantic_value_binding_error in body_type: {error:?}"));

            return Ok(TypeExpressionTemplate::Resolved(result));
        }

        let data = self.context.semantic_values().type_data(*ty);

        match data {
            bray_symbols::TypeData::ContextualSelf(context @ bray_symbols::SelfTypeContext::NamedType(_)) => {
                contextual_self_type(self.context, *context)
                    .map(TypeExpressionTemplate::Resolved)
                    .map_err(super::super::symbol::binder_error)
            }
            bray_symbols::TypeData::ContextualSelf(bray_symbols::SelfTypeContext::Implementation(implementation)) => {
                self.implementation_subject_type(*implementation)
            }
            _ => Ok(owned_template(result)),
        }
    }

    fn bind_anonymous_callable_surface(&mut self) -> BindingQueryResult<()> {
        let BoundUnitRoot::AnonymousCallable { callable, .. } = self.unit.root() else {
            return Err(binding_contract(
                SemanticQueryContext::Unit(self.unit.key().clone()),
                SemanticQueryViolation::Unsupported(SemanticDataKind::BoundUnit),
            ));
        };

        let symbol = self.unit.local_symbols().anonymous_callable(callable).ok_or_else(|| {
            binding_contract(
                SemanticQueryContext::Unit(self.unit.key().clone()),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            )
        })?;

        let syntax = self
            .unit
            .key()
            .source()
            .find_descendant::<LambdaExpressionSyntax>(|anchor| self.context.syntax(anchor))
            .ok_or_else(|| {
                binding_contract(
                    SemanticQueryContext::Unit(self.unit.key().clone()),
                    SemanticQueryViolation::Missing(SemanticDataKind::Syntax),
                )
            })?;

        let callable_type = type_binder(self.context, self.owner)?.bind_anonymous_callable_type(&syntax)?;

        let (callable_type, diagnostics) = callable_type.into_parts();

        self.diagnostics.add_range(diagnostics);

        let parameters = syntax.parameter_list().parameters().collect::<Vec<_>>();

        if parameters.len() != symbol.parameters().len() {
            return Err(binding_contract(
                SemanticQueryContext::Unit(self.unit.key().clone()),
                SemanticQueryViolation::CountMismatch {
                    data: SemanticDataKind::CallableSignature,
                    expected: symbol.parameters().len(),
                    actual: parameters.len(),
                },
            ));
        }

        for (parameter, syntax) in symbol.parameters().iter().copied().zip(parameters) {
            let ty = self.bind_type_syntax(&syntax.type_expression())?;

            self.add_evidence(local_value(parameter.into()), ty);
        }

        let result = match syntax.callable_result_clause() {
            Some(result) => self.bind_type_syntax(&result.type_expression())?,
            None => {
                let result = type_binder(self.context, self.owner)?.bind_omitted_callable_result()?;

                let (template, diagnostics) = result.into_parts();

                self.diagnostics.add_range(diagnostics);

                template
            }
        };

        let is_constant = syntax.callable_modifiers().const_token().is_some();

        // Securing cleanup capacity can fail, so `const` implies nothing about a call whose result can need it.
        let callable_type = if is_constant
            && self
                .context
                .compilation()
                .declares_owner_with_capacity(&result, self.context.cancellation())
                .map_err(binder_error)?
        {
            let stated = bray_binder::callable_execution_properties(syntax_node_view(&syntax));

            callable_type
                .with_body_execution_properties(self.context.semantic_values(), stated)
                .map_err(BindingQueryError::SemanticValue)?
        } else {
            callable_type
        };

        self.callable_type = Some(callable_type);
        self.callable_result = Some(result);

        Ok(())
    }

    fn implementation_subject_type(
        &mut self,
        implementation: bray_symbols::ImplementationSymbolId,
    ) -> BindingQueryResult<TypeExpressionTemplate> {
        let subject = self
            .context
            .resolve_symbol_query(SymbolQueryRequest::<ImplementationSubjectQuery>::new(implementation))?;

        self.diagnostics = self.diagnostics.merged(subject.diagnostics());

        Ok(owned_template(subject.value().ty()))
    }

    fn bind_runtime_default_surface(&mut self) -> BindingQueryResult<()> {
        let declaration = self.context.symbols().runtime_default_subject(self.owner).ok_or_else(|| {
            binding_contract(
                SemanticQueryContext::Symbol(self.owner),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            )
        })?;

        if matches!(declaration, AnySymbolId::CallableParameter(_)) {
            let callable = self.context.symbols().containing_symbol(declaration).ok_or_else(|| {
                binding_contract(
                    SemanticQueryContext::Symbol(declaration),
                    SemanticQueryViolation::Missing(SemanticDataKind::DeclarationRecord),
                )
            })?;

            self.bind_callable_surface(callable, false)?;
        }

        let template = self.declared_surface_value_type(declaration)?;

        let BoundUnitRoot::Expression(expression) = self.unit.root() else {
            return Err(binding_contract(
                SemanticQueryContext::Unit(self.unit.key().clone()),
                SemanticQueryViolation::Unsupported(SemanticDataKind::BoundExpression),
            ));
        };

        let value = surface_value(declaration);

        self.add_evidence(value, template);

        self.add_constraint(
            DeclaredValueTypeConstraintKind::Initializer,
            DeclaredValueTypeTerm::Expression(expression),
            value,
        );

        Ok(())
    }

    fn bind_constant_surface(&mut self) -> BindingQueryResult<()> {
        let template = self.constant_declared_type(self.owner)?;

        let BoundUnitRoot::Expression(initializer) = self.unit.root() else {
            return Err(binding_contract(
                SemanticQueryContext::Unit(self.unit.key().clone()),
                SemanticQueryViolation::Unsupported(SemanticDataKind::BoundExpression),
            ));
        };

        // A reference to an externally mutable static inside its own initializer has the type of a pointer, so the
        // initializer can't share the term of such references.
        self.add_evidence(DeclaredValueTypeTerm::ConstantResult, template);

        self.add_constraint(
            DeclaredValueTypeConstraintKind::Initializer,
            DeclaredValueTypeTerm::Expression(initializer),
            DeclaredValueTypeTerm::ConstantResult,
        );

        Ok(())
    }

    fn bind_embedded_constant_surface(&mut self) -> BindingQueryResult<()> {
        let BoundUnitRoot::Expression(expression) = self.unit.root() else {
            return Err(binding_contract(
                SemanticQueryContext::Unit(self.unit.key().clone()),
                SemanticQueryViolation::Unsupported(SemanticDataKind::BoundExpression),
            ));
        };

        let source = self.unit.key().source();

        let template = if self.unit.key().is_block_constant() {
            self.block_constant_type(source)?
        } else {
            self.embedded_constant_type(source)?
        };

        self.add_evidence(DeclaredValueTypeTerm::ConstantResult, template);

        self.add_constraint(
            DeclaredValueTypeConstraintKind::Initializer,
            DeclaredValueTypeTerm::Expression(expression),
            DeclaredValueTypeTerm::ConstantResult,
        );

        Ok(())
    }

    fn embedded_constant_type(
        &self,
        source: bray_declarations::SyntaxAnchor,
    ) -> BindingQueryResult<TypeExpressionTemplate> {
        let occurrence = ConstantExpressionOccurrenceKey::new(self.owner, source);

        let expected = self
            .context
            .compilation()
            .embedded_constant_expected_type(occurrence)
            .map_err(super::super::symbol::binder_error)?;

        Ok(match expected {
            ConstantExpressionExpectedType::Resolved(ty) => TypeExpressionTemplate::Resolved(ty),
            ConstantExpressionExpectedType::GenericParameter(parameter) => self
                .context
                .resolve_symbol_query(SymbolQueryRequest::<GenericConstParameterDeclaredTypeQuery>::new(parameter))
                .map(|result| owned_template(result.value()))?,
        })
    }

    fn bind_predicate_surface(&mut self) -> BindingQueryResult<()> {
        let predicate = PredicateDefinitionSymbolId::try_from_any(self.owner).ok_or_else(|| {
            binding_contract(
                SemanticQueryContext::Symbol(self.owner),
                SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: SemanticSymbolCategory::PredicateDefinition,
                    actual: self.owner.kind(),
                },
            )
        })?;

        let result = self
            .context
            .resolve_symbol_query(SymbolQueryRequest::<PredicateSignatureTemplateQuery>::new(predicate))?;

        for parameter in result.value().parameters() {
            let ty = self.body_type(self.owner, parameter.ty())?;

            self.add_evidence(surface_value(parameter.parameter().into()), ty);
        }

        Ok(())
    }

    fn bind_contract_surface(&mut self) -> BindingQueryResult<()> {
        self.bind_callable_surface(self.owner, false)?;

        let result = self
            .unit
            .local_symbols()
            .scopes()
            .iter()
            .find_map(bray_symbols::LocalScope::postcondition_result);

        if let Some(result) = result {
            let signature = self.callable_signature(self.owner)?;
            let callable_result = self.body_type(self.owner, signature.value().result())?;

            self.add_evidence(local_value(result.into()), callable_result);
        }

        Ok(())
    }

    fn bind_target_gate_surface(&mut self) -> BindingQueryResult<()> {
        let BoundUnitRoot::Expression(expression) = self.unit.root() else {
            return Err(binding_contract(
                SemanticQueryContext::Unit(self.unit.key().clone()),
                SemanticQueryViolation::Unsupported(SemanticDataKind::BoundExpression),
            ));
        };

        let boolean = self
            .context
            .compilation()
            .target_property_type(TargetPropertyKind::ScalarBool)
            .map_err(super::super::symbol::binder_error)?;

        self.add_evidence(
            DeclaredValueTypeTerm::Expression(expression),
            TypeExpressionTemplate::Resolved(boolean),
        );

        Ok(())
    }

    fn callable_signature(
        &self,
        owner: AnySymbolId,
    ) -> BindingQueryResult<Arc<bray_diagnostics::DiagnosticResult<CallableSignatureTemplate>>> {
        let callable = CallableSymbolId::try_from_any(owner).ok_or_else(|| {
            binding_contract(
                SemanticQueryContext::Symbol(owner),
                SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: SemanticSymbolCategory::Callable,
                    actual: owner.kind(),
                },
            )
        })?;

        self.context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
    }

    fn declared_surface_value_type(&mut self, declaration: AnySymbolId) -> BindingQueryResult<TypeExpressionTemplate> {
        match declaration {
            AnySymbolId::CallableParameter(parameter) => {
                let record = self.context.symbols().callable_parameter(parameter).ok_or_else(|| {
                    binding_contract(
                        SemanticQueryContext::Symbol(parameter.into()),
                        SemanticQueryViolation::Missing(SemanticDataKind::DeclarationRecord),
                    )
                })?;

                let signature = self.callable_signature(record.owner().into_any())?;

                let template = signature
                    .value()
                    .parameter_type_template(parameter, record.ordinal(), self.context.semantic_values())
                    .map_err(super::super::callable_signature_binding_error)?;

                self.body_type(record.owner().into_any(), &template)
            }
            AnySymbolId::StructField(field) => self
                .context
                .resolve_symbol_query(SymbolQueryRequest::<StructFieldTypeQuery>::new(field))
                .map(|result| owned_template(result.value())),
            AnySymbolId::UnionPayloadField(field) => self
                .context
                .resolve_symbol_query(SymbolQueryRequest::<UnionPayloadFieldTypeQuery>::new(field))
                .map(|result| owned_template(result.value())),
            _ => Err(binding_contract(
                SemanticQueryContext::Symbol(declaration),
                SemanticQueryViolation::Unsupported(SemanticDataKind::TypeSurface),
            )),
        }
    }

    fn constant_declared_type(&self, owner: AnySymbolId) -> BindingQueryResult<TypeExpressionTemplate> {
        match owner {
            AnySymbolId::Constant(constant) => self.constant_type(constant),
            AnySymbolId::Static(static_symbol) => self
                .context
                .resolve_symbol_query(SymbolQueryRequest::<StaticDeclaredTypeQuery>::new(static_symbol))
                .map(|result| owned_template(result.value())),
            AnySymbolId::TraitConstantMember(member) => self
                .context
                .resolve_symbol_query(SymbolQueryRequest::<TraitConstantMemberDeclaredTypeQuery>::new(member))
                .map(|result| owned_template(result.value())),
            AnySymbolId::TraitConstantFulfillment(fulfillment) => self
                .context
                .resolve_symbol_query(SymbolQueryRequest::<TraitConstantFulfillmentDeclaredTypeQuery>::new(
                    fulfillment,
                ))
                .map(|result| owned_template(result.value())),
            _ => Err(binding_contract(
                SemanticQueryContext::Symbol(owner),
                SemanticQueryViolation::Unsupported(SemanticDataKind::ConstantDefinition),
            )),
        }
    }

    pub(super) fn bind_reference_type(&mut self, target: BoundReferenceTarget) -> BindingQueryResult<()> {
        let symbol = match target {
            BoundReferenceTarget::Surface(symbol) => symbol,
            BoundReferenceTarget::Local(AnyLocalSymbolId::Constant(constant)) => {
                return self.bind_enclosing_constant_type(constant);
            }
            BoundReferenceTarget::Entry(input) => return self.bind_reference_type(input.into()),
            BoundReferenceTarget::Local(_) => return Ok(()),
        };

        let template = match symbol {
            AnySymbolId::CallableParameter(_) => Some(self.declared_surface_value_type(symbol)?),
            AnySymbolId::Constant(_)
            | AnySymbolId::TraitConstantMember(_)
            | AnySymbolId::TraitConstantFulfillment(_) => Some(self.constant_declared_type(symbol)?),
            AnySymbolId::Static(static_symbol) => {
                let declared = self.constant_declared_type(symbol)?;

                Some(static_reference_type(self.context, static_symbol, declared)?)
            }
            // A parameter of the trait that the refinement around this unit refines.
            AnySymbolId::GenericConstParameter(parameter)
                if !visible_generic_const_parameters(self.context.symbols(), self.owner).contains(&parameter) =>
            {
                let declared = self.context.resolve_symbol_query(SymbolQueryRequest::<
                    GenericConstParameterDeclaredTypeQuery,
                >::new(parameter))?;

                Some(owned_template(declared.value()))
            }
            _ => None,
        };

        if let Some(template) = template {
            let template = self.type_where_named(symbol, template)?;

            self.add_evidence(surface_value(symbol), template);
        }

        Ok(())
    }

    /// Writes the declared type of a constant for this unit. Inside a refinement, the type of a constant of the refined
    /// trait is about the `Self` and the arguments of the refinement.
    fn type_where_named(
        &self,
        symbol: AnySymbolId,
        template: TypeExpressionTemplate,
    ) -> BindingQueryResult<TypeExpressionTemplate> {
        if !matches!(
            symbol,
            AnySymbolId::TraitConstantMember(_) | AnySymbolId::GenericConstParameter(_)
        ) {
            return Ok(template);
        }

        let Some(refinement) = enclosing_refinement(self.context, self.owner)? else {
            return Ok(template);
        };

        let constants = self
            .context
            .compilation()
            .checked_constant_terms(&template)
            .map_err(super::super::symbol::binder_error)?;

        let values = self.context.semantic_values();

        // A constant with an error in the type has an error of its own.
        let Some(ty) = resolve_type_expression_template(values, &template, constants.value()) else {
            return Ok(template);
        };

        type_inside_refinement(values, refinement, ty)
            .map(TypeExpressionTemplate::Resolved)
            .map_err(BindingQueryError::SemanticValue)
    }

    /// Adds the type of a constant that a block around this unit declares. The unit that holds the block reports the
    /// errors of that type.
    fn bind_enclosing_constant_type(&mut self, constant: LocalConstantSymbolId) -> BindingQueryResult<()> {
        let locals = self.unit.local_symbols();
        let symbol = locals.constant(constant).expect("a unit retains each constant it names");

        let is_enclosing = locals
            .scope(symbol.scope())
            .is_some_and(|scope| scope.boundary() != LocalScopeBoundary::Block);

        if is_enclosing {
            let declaration = locals
                .syntax_anchor(constant.into())
                .expect("a block constant retains its declaration");

            let template = self.block_constant_type(declaration)?;

            self.add_evidence(local_value(constant.into()), template);
        }

        Ok(())
    }

    /// Returns the type that a constant declaration in a block writes, without the errors of that type.
    fn block_constant_type(
        &self,
        declaration: bray_declarations::SyntaxAnchor,
    ) -> BindingQueryResult<TypeExpressionTemplate> {
        let declaration = declaration
            .find_descendant::<ConstantDeclarationSyntax>(|anchor| self.context.syntax(anchor))
            .expect("a block constant retains its declaration syntax");

        let result = type_binder(self.context, self.owner)?.bind_type_expression(&declaration.type_expression())?;

        Ok(result.into_parts().0)
    }

    fn constant_type(&self, constant: ConstantSymbolId) -> BindingQueryResult<TypeExpressionTemplate> {
        self.context
            .resolve_symbol_query(SymbolQueryRequest::<ConstantDeclaredTypeQuery>::new(constant))
            .map(|result| owned_template(result.value()))
    }
}

fn callable_parameter_templates(
    context: &CompilationBindingContext<'_>,
    signature: &CallableSignatureTemplate,
) -> BindingQueryResult<Vec<(CallableParameterSymbolId, TypeExpressionTemplate)>> {
    let types = signature
        .parameter_type_templates(context.semantic_values())
        .map_err(super::super::callable_signature_binding_error)?;

    Ok(signature.parameters().iter().copied().zip(types).collect())
}

fn owned_template(template: &TypeExpressionTemplate) -> TypeExpressionTemplate {
    // Published query results own their templates independently. Recursive storage remains Arc-shared.
    template.clone()
}

const fn surface_value(symbol: AnySymbolId) -> DeclaredValueTypeTerm {
    DeclaredValueTypeTerm::Value(BoundReferenceTarget::Surface(symbol))
}

/// Returns the type of a reference to a static, which gives a raw pointer to native storage.
pub(in crate::compilation::binder) fn static_reference_type(
    context: &CompilationBindingContext<'_>,
    declaration: bray_symbols::StaticSymbolId,
    declared: TypeExpressionTemplate,
) -> BindingQueryResult<TypeExpressionTemplate> {
    let record = context.static_symbol(declaration)?.ok_or_else(|| {
        binding_contract(
            SemanticQueryContext::Symbol(declaration.into()),
            SemanticQueryViolation::Missing(SemanticDataKind::DeclarationRecord),
        )
    })?;

    let exposes_address = match record.syntax_anchor() {
        Some(anchor) => {
            let syntax = anchor
                .find_descendant::<StaticDeclarationSyntax>(|anchor| context.compilation().syntax(anchor))
                .ok_or_else(|| {
                    binding_contract(
                        SemanticQueryContext::Symbol(declaration.into()),
                        SemanticQueryViolation::Missing(SemanticDataKind::Syntax),
                    )
                })?;

            syntax.static_declaration_modifiers().extern_token().is_some()
                || (syntax.mut_token().is_some() && syntax.static_directives().symbol_directives().next().is_some())
        }
        None => context
            .compilation()
            .imported_native_boundary_with_cancellation(declaration.into(), context.cancellation())
            .map_err(super::super::symbol::binder_error)?
            .is_some_and(|boundary| {
                matches!(
                    boundary.kind(),
                    bray_package_interface::InterfaceNativeBoundaryKind::Static { .. }
                )
            }),
    };

    if !exposes_address {
        return Ok(declared);
    }

    let available = context.compilation().available_compiler_known_symbols();

    let raw_pointer = available
        .representation_symbol::<bray_symbols::StructSymbolId>(RepresentationRole::RawPointer)
        .ok_or_else(|| {
            binding_contract(
                SemanticQueryContext::CompilerKnownRepresentation(RepresentationRole::RawPointer),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            )
        })?;

    let raw_pointer = available.provider().symbol(raw_pointer).ok_or_else(|| {
        binding_contract(
            SemanticQueryContext::Symbol(raw_pointer.into()),
            SemanticQueryViolation::Missing(SemanticDataKind::DeclarationRecord),
        )
    })?;

    let [parameter] = raw_pointer.generic_type_parameters() else {
        return Err(binding_contract(
            SemanticQueryContext::Symbol(raw_pointer.id().into()),
            SemanticQueryViolation::CountMismatch {
                data: SemanticDataKind::GenericSubstitution,
                expected: 1,
                actual: raw_pointer.generic_type_parameters().len(),
            },
        ));
    };

    Ok(TypeExpressionTemplate::Named {
        definition: NamedTypeSymbolId::Struct(raw_pointer.id()),
        parameters: Arc::from([GenericParameterSymbolId::Type(*parameter)]),
        arguments: Arc::from([GenericArgumentTemplate::Type(declared)]),
    })
}
