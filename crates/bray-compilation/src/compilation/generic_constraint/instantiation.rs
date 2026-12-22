use std::collections::BTreeMap;

use bray_binder::{SymbolQueryErrorProvider, SymbolQueryProvider};
use bray_bound_tree::{
    BoundBlockItem, BoundCallableTarget, BoundExpression, BoundExpressionId, BoundReferenceTarget,
    BoundStructuredExpressionKind, BoundUnit, CheckedExpressionSemantics, DeclaredValueTypeTemplates,
    DeclaredValueTypeTerm, SemanticSelection,
};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel};
use bray_diagnostics::{DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, SeverityKind};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableSignatureQuery, CallableSymbolId, CheckedConstraintKind, ConstantDeclaredTypeQuery,
    DeclaredStorageShape, GenericArgument, GenericConstraintObligationKey, GenericConstraintTemplate,
    GenericConstraintsQuery, GenericDeclarationTemplateQuery, GenericOwnerId, GenericSubstitutionId,
    ImplementationCoherenceQuery, ImplementationSubjectQuery, ImplementationSymbolId, ImplementedTraitApplicationQuery,
    InherentTypeMemberSymbolId, InherentTypeMemberValueQuery, NamedTypeSymbolId, ProofOutcome, SemanticValueStore,
    StaticDeclaredTypeQuery, SymbolQueryContract, SymbolQueryRequest, TraitApplicationId,
    TraitConstantFulfillmentDeclaredTypeQuery, TraitConstantMemberDeclaredTypeQuery, TraitTypeFulfillmentValueQuery,
    TypeData, TypeExpressionTemplate, TypeExpressionTemplatePart, TypeId,
};

use super::failed_constants::FailedConstantSearch;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::operation::inapplicable_member_diagnostic;
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Checks the types that a body writes.
    pub(in crate::compilation) fn written_body_type_diagnostics(
        &self,
        bound: &BoundUnit,
        declared: &DeclaredValueTypeTemplates,
        semantics: &CheckedExpressionSemantics,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut diagnostics = DiagnosticBag::new();

        for (expression, node) in bound.tree().expressions() {
            let types = self.applied_expression_types(bound, semantics, expression, node, cancellation)?;
            let span = span_of(node.origin().source_anchor().syntax());

            self.report_type_applications(types, span, cancellation, &mut diagnostics)?;
        }

        let written = written_types(bound, declared);

        if written.is_empty() {
            return Ok(diagnostics);
        }

        let owner = self
            .symbol_graph()?
            .symbol_for_key(bound.key().declared_owner())
            .expect("a checked unit retains its declaration");

        for (template, span) in written {
            self.report_written_type(owner, template, span, cancellation, &mut diagnostics)?;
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
        let written_type = |expression: BoundExpressionId| {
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
                if construction.head().is_some_and(|head| !written_type(head)) =>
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
        let symbols = self.symbol_graph()?;

        let mut diagnostics = DiagnosticBag::new();

        for (field, template) in storage_members(representation.value().storage()) {
            let Some(anchor) = field.and_then(|field| symbols.declaration_syntax_anchor(field)) else {
                continue;
            };

            self.report_constant_values(template.constant_expressions(), cancellation, &mut diagnostics)?;

            self.report_declared_type(
                definition.into_any(),
                template,
                span_of(anchor),
                cancellation,
                &mut diagnostics,
            )?;
        }

        Ok(diagnostics)
    }

    /// Checks the types that a constant, a static, a type member or an implementation header writes. Any other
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

        let Some(anchor) = self.symbol_graph()?.declaration_syntax_anchor(request.symbol()) else {
            return Ok(diagnostics);
        };

        let template = self
            .binding_context(cancellation)?
            .resolve_symbol_query(request)
            .map_err(binding_query_error)?;

        self.report_constant_values(template.value().constant_expressions(), cancellation, &mut diagnostics)?;

        self.report_declared_type(
            request.symbol(),
            template.value(),
            span_of(anchor),
            cancellation,
            &mut diagnostics,
        )?;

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

        if let Some(application) = coherence.value().trait_application() {
            types.push(self.applied_trait(application)?);
        }

        self.report_type_applications(types.iter().copied(), span, cancellation, &mut diagnostics)?;
        FailedConstantSearch::new(self, cancellation)?.report_types(types, span, &mut diagnostics)?;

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

        self.report_type_applications(types.iter().copied(), span, cancellation, &mut diagnostics)?;
        FailedConstantSearch::new(self, cancellation)?.report_types(types, span, &mut diagnostics)?;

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

        let symbols = self.symbol_graph()?;
        let mut diagnostics = DiagnosticBag::new();
        let anchor = |symbol: AnySymbolId| symbols.declaration_syntax_anchor(symbol).map(span_of);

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
            if let Some(span) = anchor((*parameter).into()) {
                self.report_declared_type(callable.into_any(), ty, span, cancellation, &mut diagnostics)?;
            }
        }

        if let Some(span) = anchor(callable.into_any()) {
            self.report_declared_type(callable.into_any(), template.result(), span, cancellation, &mut diagnostics)?;
        }

        Ok(diagnostics)
    }

    /// Reports the parts of a type written in `declaration` that its arguments don't allow, and the constant expressions
    /// that fail for them.
    fn report_declared_type(
        &self,
        declaration: AnySymbolId,
        template: &TypeExpressionTemplate,
        span: SourceSpan,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        self.report_written_type(declaration, template, span, cancellation, diagnostics)?;

        let ty = self.resolve_declared_type(template, cancellation)?;

        FailedConstantSearch::new(self, cancellation)?.report_types(ty, span, diagnostics)?;

        Ok(())
    }

    /// Reports the parts of a type written in `declaration` that its arguments don't allow.
    fn report_written_type(
        &self,
        declaration: AnySymbolId,
        template: &TypeExpressionTemplate,
        span: SourceSpan,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        let Some(ty) = self.resolve_declared_type(template, cancellation)? else {
            return Ok(());
        };

        self.report_type_applications([ty], span, cancellation, diagnostics)?;

        // A type member is only a name for a type. What uses the name for a place is checked.
        let is_type_member = matches!(
            declaration,
            AnySymbolId::InherentTypeMember(_) | AnySymbolId::TraitTypeFulfillment(_)
        );

        if !is_type_member && let Some(problem) = bray_checker::stored_type_problem(self.semantic_value_store()?, ty) {
            let id = DiagnosticId::from_index(diagnostics.len());

            diagnostics.add(bray_checker::invalid_stored_type_diagnostic(id, span, problem));
        }

        let mut members = Vec::new();

        template.visit(&mut |part| {
            if let TypeExpressionTemplatePart::Type(TypeExpressionTemplate::InherentTypeMember {
                member,
                implementation,
                ..
            }) = part
            {
                members.push((*member, *implementation));
            }
        });

        for (member, implementation) in members {
            self.report_type_member(declaration, (member, implementation), span, cancellation, diagnostics)?;
        }

        Ok(())
    }

    /// Reports a type member of an implementation whose `with(...)` clause isn't proven for the written type, and that
    /// type's own applications.
    fn report_type_member(
        &self,
        declaration: AnySymbolId,
        (member, implementation): (InherentTypeMemberSymbolId, GenericSubstitutionId),
        span: SourceSpan,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let owner = values.generic_substitution_data(implementation).owner();

        let implementing = ImplementationSymbolId::try_from_any(owner.symbol())
            .expect("the arguments of a type member belong to its implementation");

        // The declarations of the implementation and of the constraints report their own errors.
        let mut reported = DiagnosticBag::new();

        let subject = self.resolve_implementation_self_type(&context, implementing, &mut reported)?;

        let subject = values
            .substitute_type(subject, implementation)
            .map_err(FactQueryError::SemanticValueStore)?;

        self.report_type_applications([subject], span, cancellation, diagnostics)?;

        let outcome = bray_checker::declared_constraint_outcome(
            &self.checker_context(cancellation)?,
            declaration,
            GenericConstraintObligationKey::new(owner, implementation),
            &mut reported,
        )
        .map_err(FactQueryError::from)?;

        if matches!(outcome, ProofOutcome::Disproven | ProofOutcome::Unknown) {
            diagnostics.add(inapplicable_member_diagnostic(
                &context,
                DiagnosticId::from_index(diagnostics.len()),
                member.into(),
                subject,
                span,
            )?);
        }

        Ok(())
    }

    /// Returns a written type with the values of its constant arguments.
    pub(super) fn applied_type(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<TypeId, FactQueryError> {
        // An argument without a value has its own error where it is written.
        let mut reported = DiagnosticBag::new();

        bray_checker::normalize_type_valued_members(&self.checker_context(cancellation)?, ty, &mut reported)
            .map_err(FactQueryError::from)
    }

    /// Reports each concrete application of a generic type or trait inside some types whose `with(...)` clauses don't
    /// hold. An open application is checked where it becomes concrete.
    fn report_type_applications(
        &self,
        types: impl IntoIterator<Item = TypeId>,
        span: SourceSpan,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut failed = Vec::new();

        // The declaration that `Self` stands for checks its own conditions, so only what is written counts here.
        for ty in types.into_iter().flat_map(|ty| type_applications(values, ty)) {
            let Some(application) = concrete_application(values, self.applied_type(ty, cancellation)?) else {
                continue;
            };

            let outcome = match self.generic_constraint_satisfaction_with_cancellation(
                GenericConstraintObligationKey::new(application.owner, application.substitution),
                cancellation,
            ) {
                Ok(outcome) => *outcome.value(),
                // The clause itself names the type, as in `with(N == Loop<1>.SIZE)`. Every other use checks it.
                Err(FactQueryError::Cycle(_)) => continue,
                Err(error) => return Err(error),
            };

            if outcome == ProofOutcome::Disproven && !failed.contains(&application.ty) {
                failed.push(application.ty);
            }
        }

        if failed.is_empty() {
            return Ok(());
        }

        let checker = self.checker_context(cancellation)?;

        for application in failed {
            diagnostics.add(
                Diagnostic::new(
                    DiagnosticId::from_index(diagnostics.len()),
                    DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied,
                    SeverityKind::Error,
                )
                .with_arg(DiagnosticArg::actual_type(
                    bray_checker::diagnostic_type(&checker, application).map_err(FactQueryError::from)?,
                ))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnsatisfiedTypeConstraint, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::MeetTypeConstraints)),
            );
        }

        Ok(())
    }
}

/// A type or trait applied to generic arguments that depend on no generic parameter.
pub(super) struct ConcreteApplication {
    pub(super) ty: TypeId,
    pub(super) owner: GenericOwnerId,
    pub(super) substitution: GenericSubstitutionId,
}

/// Returns a type as an application of its declaration, when its arguments depend on no generic parameter.
pub(super) fn concrete_application(values: &SemanticValueStore, ty: TypeId) -> Option<ConcreteApplication> {
    let (definition, substitution) = applied_declaration(values, ty)?;

    values.substitution_is_concrete(substitution).then(|| ConcreteApplication {
        ty,
        owner: GenericOwnerId::try_new(definition).expect("a named type or trait owns its constraints"),
        substitution,
    })
}

fn applied_declaration(values: &SemanticValueStore, ty: TypeId) -> Option<(AnySymbolId, GenericSubstitutionId)> {
    match values.type_data(ty) {
        TypeData::Named { definition, substitution } => Some((definition.into_any(), *substitution)),
        TypeData::TraitView(application) => {
            let application = values.trait_application_data(*application);

            Some((AnySymbolId::from(application.definition()), application.substitution()))
        }
        _ => None,
    }
}

/// Returns the named types and trait views inside a type, the innermost ones first.
pub(super) fn type_applications(values: &SemanticValueStore, ty: TypeId) -> Vec<TypeId> {
    let mut applications = Vec::new();

    add_type_applications(values, ty, &mut applications);

    applications
}

fn add_type_applications(values: &SemanticValueStore, ty: TypeId, applications: &mut Vec<TypeId>) {
    match values.type_data(ty) {
        TypeData::Named { .. } | TypeData::TraitView(_) => {
            let (_, substitution) = applied_declaration(values, ty).expect("the type applies a declaration");

            for binding in values.generic_substitution_data(substitution).bindings() {
                if let GenericArgument::Type(argument) = binding.argument() {
                    add_type_applications(values, argument, applications);
                }
            }

            applications.push(ty);
        }
        TypeData::Borrow { target: part, .. }
        | TypeData::Array { element: part, .. }
        | TypeData::FlexibleArray(part)
        | TypeData::Slice(part)
        | TypeData::Nullable(part)
        | TypeData::OwnedIndirection { target: part, .. } => {
            add_type_applications(values, *part, applications);
        }
        TypeData::Tuple(elements) => {
            for element in elements.iter() {
                add_type_applications(values, *element, applications);
            }
        }
        TypeData::Callable(callable) => {
            for parameter in callable.parameters() {
                add_type_applications(values, parameter.ty(), applications);
            }

            add_type_applications(values, callable.result(), applications);
        }
        TypeData::Error
        | TypeData::ExactInteger { .. }
        | TypeData::Generator(_)
        | TypeData::ContextualSelf(_)
        | TypeData::TypeParameter(_)
        | TypeData::TypeValuedMemberProjection { .. } => {}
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

/// Returns the types that a body writes for its own declarations and conversions, with their places.
pub(super) fn written_types<'unit>(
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
                    written.insert(
                        DeclaredValueTypeTerm::Pattern(*pattern),
                        structured.origin().source_anchor().syntax(),
                    );
                }
            }
            _ => {}
        }
    }

    declared
        .evidence()
        .iter()
        .filter_map(|evidence| {
            let syntax = written.get(&evidence.term())?;

            Some((evidence.template(), span_of(*syntax)))
        })
        .collect()
}

pub(super) fn span_of(anchor: SyntaxAnchor) -> SourceSpan {
    SourceSpan::new(anchor.source_id(), anchor.range())
}
