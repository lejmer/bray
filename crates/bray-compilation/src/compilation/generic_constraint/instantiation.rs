use std::collections::BTreeMap;

use bray_binder::{SymbolQueryErrorProvider, SymbolQueryProvider};
use bray_bound_tree::{
    BoundBlockItem, BoundCallableTarget, BoundExpression, BoundExpressionId, BoundReferenceTarget,
    BoundStructuredExpressionKind, BoundUnit, BoundUnitRoot, CheckedExpressionSemantics, DeclaredValueTypeTemplates,
    DeclaredValueTypeTerm, SemanticSelection,
};
use bray_checker::CheckerUnitView;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableSignatureQuery, CallableSymbolId, CheckedConstraintKind, ConstantDeclaredTypeQuery,
    DeclaredStorageShape, GenericArgument, GenericConstraintTemplate, GenericConstraintsQuery,
    GenericDeclarationTemplateQuery, GenericOwnerId, ImplementationCoherenceQuery, ImplementationSubjectQuery,
    ImplementationSymbolId, ImplementedTraitApplicationQuery, InherentTypeMemberValueQuery, NamedTypeSymbolId,
    RefinedTraitApplicationQuery, StaticDeclaredTypeQuery, SymbolQueryContract, SymbolQueryRequest, TraitApplicationId,
    TraitConstantFulfillmentDeclaredTypeQuery, TraitConstantMemberDeclaredTypeQuery, TraitSymbolId,
    TraitTypeFulfillmentValueQuery, TypeData, TypeExpressionTemplate, TypeId,
};
use bray_syntax::{CallableResultClauseSyntax, TypeExpressionSyntax, TypedIdentifierSyntax};

use super::application::TypePlace;
use super::failed_uses::FailedUseSearch;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::state::Compilation;
use crate::compilation::trait_refinement::{refined_trait_application, refined_trait_span};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Checks the types that a body writes.
    pub(in crate::compilation) fn written_body_type_diagnostics(
        &self,
        request: CheckerUnitView<'_, CompilationCheckerContext<'_>>,
        declared: &DeclaredValueTypeTemplates,
        semantics: &CheckedExpressionSemantics,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let bound = request.unit();
        let place = TypePlace::Unit(request);
        let mut diagnostics = DiagnosticBag::new();

        for (expression, node) in bound.tree().expressions() {
            let types = self.applied_expression_types(bound, semantics, expression, node, cancellation)?;
            let span = span_of(node.origin().source_anchor());

            self.report_type_applications(place, types, span, cancellation, &mut diagnostics)?;
        }

        for (template, span) in self.written_types(bound, declared) {
            self.report_written_type(place, template, span, cancellation, &mut diagnostics)?;
        }

        Ok(diagnostics)
    }

    /// Returns the types that an expression applies to arguments: the type it constructs or names, and the type
    /// arguments and the result of a call to a generic function.
    pub(super) fn applied_expression_types(
        &self,
        bound: &BoundUnit,
        semantics: &CheckedExpressionSemantics,
        expression: BoundExpressionId,
        node: &BoundExpression,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        let names_type = |expression: BoundExpressionId| {
            matches!(
                bound.view().expression(expression),
                Some(BoundExpression::Name(name)) if name.generic_argument_list().is_some()
            )
        };

        let types = semantics.types();
        let result = || types.expression(expression).filter(|ty| !ty.is_recovered()).map(|ty| ty.ty());

        match node {
            BoundExpression::Name(name)
                if name.generic_argument_list().is_some() && name.target().is_compile_time_qualifier() =>
            {
                // The access that the name qualifies reports the name's own errors.
                let ty = self.member_receiver_type(
                    &self.binding_context(cancellation)?,
                    bound,
                    types,
                    expression,
                    &mut DiagnosticBag::new(),
                )?;

                Ok(ty.into_iter().collect())
            }
            BoundExpression::StructConstruction(construction)
                if construction.head().is_some_and(|head| !names_type(head)) =>
            {
                Ok(result().into_iter().collect())
            }
            // The receiver of a method was checked where its own type is written.
            BoundExpression::Call(call)
                if !call.generic_arguments().is_empty()
                    || matches!(bound.view().expression(call.callee()), Some(BoundExpression::Name(_))) =>
            {
                let Some(SemanticSelection::Call(selected)) = semantics.selections().expression(expression) else {
                    return Ok(Vec::new());
                };

                let BoundCallableTarget::Declaration(instance) = selected.target() else {
                    return Ok(Vec::new());
                };

                let bindings = self
                    .semantic_value_store()?
                    .generic_substitution_data(instance.substitution())
                    .bindings();

                if bindings.is_empty() {
                    return Ok(Vec::new());
                }

                Ok(bindings
                    .iter()
                    .filter_map(|binding| match binding.argument() {
                        GenericArgument::Type(ty) => Some(ty),
                        GenericArgument::Constant(_) => None,
                    })
                    .chain(result())
                    .collect())
            }
            _ => Ok(Vec::new()),
        }
    }

    /// Checks the types of the fields of a struct or union.
    pub(in crate::compilation) fn field_type_diagnostics(
        &self,
        definition: NamedTypeSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;

        let mut diagnostics = DiagnosticBag::new();

        for (field, template) in storage_members(representation.value().storage()) {
            let Some(field) = field else {
                continue;
            };

            let Some(span) = self.written_type_span(field)? else {
                continue;
            };

            self.report_constant_values(template.constant_expressions(), cancellation, &mut diagnostics)?;

            self.report_declared_type(definition.into_any(), template, span, cancellation, &mut diagnostics)?;
        }

        Ok(diagnostics)
    }

    /// Checks the types that a constant, a static, a type member, a refinement or an implementation header writes. Any other
    /// declaration has nothing to check here.
    pub(in crate::compilation) fn declared_type_diagnostics(
        &self,
        declaration: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        match declaration {
            AnySymbolId::Constant(id) => {
                self.written_type_diagnostics(SymbolQueryRequest::<ConstantDeclaredTypeQuery>::new(id), cancellation)
            }
            AnySymbolId::Static(id) => {
                self.written_type_diagnostics(SymbolQueryRequest::<StaticDeclaredTypeQuery>::new(id), cancellation)
            }
            AnySymbolId::TraitConstantMember(id) => self.written_type_diagnostics(
                SymbolQueryRequest::<TraitConstantMemberDeclaredTypeQuery>::new(id),
                cancellation,
            ),
            AnySymbolId::TraitConstantFulfillment(id) => self.written_type_diagnostics(
                SymbolQueryRequest::<TraitConstantFulfillmentDeclaredTypeQuery>::new(id),
                cancellation,
            ),
            AnySymbolId::InherentTypeMember(id) => {
                self.written_type_diagnostics(SymbolQueryRequest::<InherentTypeMemberValueQuery>::new(id), cancellation)
            }
            AnySymbolId::TraitTypeFulfillment(id) => self
                .written_type_diagnostics(SymbolQueryRequest::<TraitTypeFulfillmentValueQuery>::new(id), cancellation),
            AnySymbolId::Trait(id) => self.refinement_header_diagnostics(id, cancellation),
            _ => match ImplementationSymbolId::try_from_any(declaration) {
                Some(implementation) => self.implementation_header_diagnostics(implementation, cancellation),
                None => Ok(DiagnosticBag::new()),
            },
        }
    }

    fn written_type_diagnostics<'compilation, F>(
        &'compilation self,
        request: SymbolQueryRequest<F>,
        cancellation: &'compilation CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError>
    where
        F: SymbolQueryContract<Value = TypeExpressionTemplate>,
        CompilationBindingContext<'compilation>:
            SymbolQueryErrorProvider<UpstreamError = FactQueryError> + SymbolQueryProvider<F>,
    {
        let mut diagnostics = DiagnosticBag::new();

        let Some(span) = self.written_type_span(request.symbol())? else {
            return Ok(diagnostics);
        };

        let template = self
            .binding_context(cancellation)?
            .resolve_symbol_query(request)
            .map_err(binding_query_error)?;

        self.report_constant_values(template.value().constant_expressions(), cancellation, &mut diagnostics)?;

        self.report_declared_type(request.symbol(), template.value(), span, cancellation, &mut diagnostics)?;

        Ok(diagnostics)
    }

    fn implementation_header_diagnostics(
        &self,
        implementation: ImplementationSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut diagnostics = DiagnosticBag::new();

        let Some(anchor) = self.symbol_graph()?.declaration_syntax_anchor(implementation.into_any()) else {
            return Ok(diagnostics);
        };

        let context = self.binding_context(cancellation)?;

        let subject = context
            .resolve_symbol_query(SymbolQueryRequest::<ImplementationSubjectQuery>::new(implementation))
            .map_err(binding_query_error)?;

        let implemented = context
            .resolve_symbol_query(SymbolQueryRequest::<ImplementedTraitApplicationQuery>::new(implementation))
            .map_err(binding_query_error)?;

        self.report_constant_values(
            subject.value().ty().constant_expressions().into_iter().chain(
                implemented
                    .value()
                    .iter()
                    .flat_map(|application| application.constant_expressions()),
            ),
            cancellation,
            &mut diagnostics,
        )?;

        let coherence = context
            .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))
            .map_err(binding_query_error)?;

        if coherence.diagnostics().has_errors() {
            // A header that needs its own implementation has constants with a value but no type.
            if !diagnostics.has_errors() {
                diagnostics.add_range(coherence.diagnostics().iter().cloned());
            }

            return Ok(diagnostics);
        }

        let span = span_of(anchor);

        let mut types = vec![coherence.value().subject()];

        self.report_type_applications(TypePlace::Subject, types.iter().copied(), span, cancellation, &mut diagnostics)?;

        if let Some(application) = coherence.value().trait_application() {
            let application = self.applied_trait(application)?;

            self.report_type_applications(
                TypePlace::Declaration(implementation.into_any()),
                [application],
                span,
                cancellation,
                &mut diagnostics,
            )?;

            types.push(application);
        }

        FailedUseSearch::new(self, cancellation)?.report_types(types, span, &mut diagnostics)?;

        Ok(diagnostics)
    }

    /// Checks the trait application that a refinement refines.
    fn refinement_header_diagnostics(
        &self,
        refinement: TraitSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        let Some(span) = refined_trait_span(&context, refinement).map_err(binding_query_error)? else {
            return Ok(DiagnosticBag::new());
        };

        let template = context
            .resolve_symbol_query(SymbolQueryRequest::<RefinedTraitApplicationQuery>::new(refinement))
            .map_err(binding_query_error)?;

        let mut diagnostics = template.diagnostics().clone();

        self.report_constant_values(
            template
                .value()
                .iter()
                .flat_map(|application| application.constant_expressions()),
            cancellation,
            &mut diagnostics,
        )?;

        if diagnostics.has_errors() {
            return Ok(diagnostics);
        }

        if let Some(refined) = refined_trait_application(&context, refinement).map_err(binding_query_error)? {
            let refined = self.applied_trait(refined)?;

            self.report_type_applications(
                TypePlace::Declaration(refinement.into()),
                [refined],
                span,
                cancellation,
                &mut diagnostics,
            )?;

            FailedUseSearch::new(self, cancellation)?.report_types([refined], span, &mut diagnostics)?;
        }

        Ok(diagnostics)
    }

    /// Checks the types and traits that the `with(...)` clause of a declaration writes.
    pub(in crate::compilation) fn constraint_type_diagnostics(
        &self,
        declaration: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut diagnostics = DiagnosticBag::new();

        let (Some(owner), Some(anchor)) = (
            GenericOwnerId::try_new(declaration),
            self.symbol_graph()?.declaration_syntax_anchor(declaration),
        ) else {
            return Ok(diagnostics);
        };

        let context = self.binding_context(cancellation)?;

        let template = context
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
            .map_err(binding_query_error)?;

        self.report_constant_values(
            template
                .value()
                .constraints()
                .iter()
                .flat_map(GenericConstraintTemplate::constant_expressions),
            cancellation,
            &mut diagnostics,
        )?;

        let constraints = context
            .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        let mut types = Vec::new();

        for constraint in constraints.value().constraints() {
            match constraint.kind() {
                CheckedConstraintKind::TraitSatisfaction { subject, application } => {
                    types.extend([subject, self.applied_trait(application)?]);
                }
                CheckedConstraintKind::TypeEquality { left, right } => types.extend([left, right]),
                CheckedConstraintKind::Condition { subject, .. } => types.push(subject),
                CheckedConstraintKind::Predicate(_) => {}
            }
        }

        let span = span_of(anchor);

        self.report_type_applications(
            TypePlace::Declaration(declaration),
            types.iter().copied(),
            span,
            cancellation,
            &mut diagnostics,
        )?;

        FailedUseSearch::new(self, cancellation)?.report_types(types, span, &mut diagnostics)?;

        Ok(diagnostics)
    }

    fn applied_trait(&self, application: TraitApplicationId) -> Result<TypeId, FactQueryError> {
        self.semantic_value_store()?
            .intern_type(TypeData::TraitView(application))
            .map_err(FactQueryError::SemanticValueStore)
    }

    /// Checks the parameter and result types of a callable.
    pub(in crate::compilation) fn signature_type_diagnostics(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let signature = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
            .map_err(binding_query_error)?;

        let mut diagnostics = DiagnosticBag::new();

        // A signature with errors was reported where it is written.
        if signature.diagnostics().has_errors() {
            return Ok(diagnostics);
        }

        let template = signature.value();
        let values = self.semantic_value_store()?;

        let parameters = template
            .parameter_type_templates(values)
            .expect("a checked signature has a callable type with one type for each parameter");

        self.report_constant_values(
            parameters
                .iter()
                .chain([template.result()])
                .flat_map(TypeExpressionTemplate::constant_expressions),
            cancellation,
            &mut diagnostics,
        )?;

        for (parameter, ty) in template.parameters().iter().zip(&parameters) {
            if let Some(span) = self.written_type_span((*parameter).into())? {
                self.report_declared_type(callable.into_any(), ty, span, cancellation, &mut diagnostics)?;
            }
        }

        if let Some(span) = self.written_type_span(callable.into_any())? {
            self.report_declared_type(callable.into_any(), template.result(), span, cancellation, &mut diagnostics)?;
        }

        Ok(diagnostics)
    }

    /// Returns the place of the type that a declaration writes, or of the declaration when it leaves the type out. A
    /// declaration of another package has no place.
    pub(super) fn written_type_span(&self, declaration: AnySymbolId) -> Result<Option<SourceSpan>, FactQueryError> {
        let anchor = self.symbol_graph()?.declaration_syntax_anchor(declaration);

        Ok(anchor.map(|anchor| span_of(self.written_type(anchor))))
    }

    /// Reports the parts of a type written in `declaration` that its arguments don't allow, and what fails for them.
    fn report_declared_type(
        &self,
        declaration: AnySymbolId,
        template: &TypeExpressionTemplate,
        span: SourceSpan,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        self.report_written_type(TypePlace::Declaration(declaration), template, span, cancellation, diagnostics)?;

        let ty = self.resolve_declared_type(template, cancellation)?;

        FailedUseSearch::new(self, cancellation)?.report_types(ty, span, diagnostics)?;

        Ok(())
    }
}

/// Returns the fields of a struct or of the variants of a union, with their types.
pub(super) fn storage_members(storage: &DeclaredStorageShape) -> Vec<(Option<AnySymbolId>, &TypeExpressionTemplate)> {
    match storage {
        DeclaredStorageShape::Structure(members) => members
            .iter()
            .map(|member| (member.field().map(AnySymbolId::from), member.ty()))
            .collect(),
        DeclaredStorageShape::Union(variants) => variants
            .iter()
            .flat_map(|variant| variant.members())
            .map(|member| (member.field().map(AnySymbolId::from), member.ty()))
            .collect(),
    }
}

impl Compilation {
    /// Returns the types that a body writes for its own declarations and conversions, with their places. The parameters and
    /// the result of a lambda belong to its body.
    pub(super) fn written_types<'unit>(
        &self,
        bound: &BoundUnit,
        declared: &'unit DeclaredValueTypeTemplates,
    ) -> Vec<(&'unit TypeExpressionTemplate, SourceSpan)> {
        let mut written = BTreeMap::new();

        for (_, block) in bound.tree().blocks() {
            for item in block.items() {
                match item {
                    BoundBlockItem::LocalBinding(binding) => {
                        if let Some(reference) = binding.declared_type() {
                            written.insert(DeclaredValueTypeTerm::Pattern(binding.pattern()), reference.syntax());
                        }
                    }
                    BoundBlockItem::LocalConstant(constant) => {
                        if let Some(symbol) = constant.symbol() {
                            written.insert(
                                DeclaredValueTypeTerm::Value(BoundReferenceTarget::Local(symbol.into())),
                                constant.declared_type().syntax(),
                            );
                        }
                    }
                    BoundBlockItem::Expression(_) => {}
                }
            }
        }

        for (expression, node) in bound.tree().expressions() {
            match node {
                BoundExpression::BoxConstruction(construction) => {
                    if let Some(policy) = construction.policy() {
                        written.insert(DeclaredValueTypeTerm::BoxStoragePolicy(expression), policy.syntax());
                    }
                }
                BoundExpression::Conversion(conversion) => {
                    written.insert(DeclaredValueTypeTerm::Expression(expression), conversion.target_syntax());
                }
                BoundExpression::Structured(structured) if structured.kind() == BoundStructuredExpressionKind::With => {
                    for pattern in structured.patterns() {
                        written.insert(DeclaredValueTypeTerm::Pattern(*pattern), structured.origin().source_anchor());
                    }
                }
                _ => {}
            }
        }

        let mut types = Vec::new();

        if let BoundUnitRoot::AnonymousCallable { callable, .. } = bound.root() {
            let symbols = bound.local_symbols();

            let lambda = symbols.anonymous_callable(callable).expect("the unit of a lambda declares it");

            for parameter in lambda.parameters() {
                let anchor = symbols
                    .anonymous_parameter(*parameter)
                    .and_then(|parameter| parameter.key().anchors().first())
                    .expect("a lambda writes its parameters");

                written.insert(
                    DeclaredValueTypeTerm::Value(BoundReferenceTarget::Local((*parameter).into())),
                    self.written_type(*anchor),
                );
            }

            let result = declared.callable_result().expect("a lambda has a result type");

            types.push((result, span_of(self.written_type(bound.key().source()))));
        }

        types.extend(declared.evidence().iter().filter_map(|evidence| {
            let syntax = written.get(&evidence.term())?;

            Some((evidence.template(), span_of(*syntax)))
        }));

        types
    }

    /// Returns the type that a declaration or a lambda writes, or all of it when it leaves the type out.
    fn written_type(&self, declaration: SyntaxAnchor) -> SyntaxAnchor {
        let ty = declaration
            .find_child::<CallableResultClauseSyntax>(|anchor| self.syntax(anchor))
            .map(|result| result.type_expression())
            .or_else(|| {
                let named = declaration.find_child::<TypedIdentifierSyntax>(|anchor| self.syntax(anchor))?;

                Some(named.type_expression())
            })
            .or_else(|| declaration.find_child::<TypeExpressionSyntax>(|anchor| self.syntax(anchor)));

        ty.map_or(declaration, |ty| SyntaxAnchor::from_node(&ty))
    }
}

pub(super) fn span_of(anchor: SyntaxAnchor) -> SourceSpan {
    anchor.span()
}
