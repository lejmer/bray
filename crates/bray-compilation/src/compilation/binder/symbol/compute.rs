use crate::compilation::binder::BindingQueryResult;
use bray_binder::{BindingQueryContext, BindingQueryError, SymbolQueryProvider};
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{
    AnySymbolId, CallableConstness, CallableContractTypeQuery, CallableSignatureQuery, CallableSymbolId,
    ConstantDeclaredTypeQuery, ExactSymbolId, GenericConstParameterDeclaredTypeQuery, GenericConstParameterSymbolId,
    ImplementationCoherenceKey, ImplementationCoherenceQuery, ImplementationSubjectQuery,
    ImplementationSubjectTemplate, ImplementationSymbolId, ImplementedTraitApplicationQuery,
    InherentTypeMemberValueQuery, RefinedTraitApplicationQuery, StaticDeclaredTypeQuery, StructFieldTypeQuery,
    SymbolOrigin, SymbolQueryContract, SymbolQueryRequest, TraitConstantFulfillmentDeclaredTypeQuery,
    TraitConstantMemberDeclaredTypeQuery, TraitTypeFulfillmentValueQuery, UnionPayloadFieldTypeQuery,
};
use bray_syntax::{
    CallableContractDeclarationSyntax, ConstantDeclarationSyntax, GenericConstParameterSyntax,
    ImplementationSubjectSyntax, ImplementationTypeMemberBindingSyntax, StaticDeclarationSyntax,
    StructFieldDeclarationSyntax, SyntaxKind, SyntaxWalkControl, TraitApplicationSyntax,
    TraitConstantMemberDeclarationSyntax, TypeExpressionSyntax, UnionPayloadFieldSyntax, walk_direct_child_nodes,
};

use super::super::context::CompilationBindingContext;
use super::binding::CompilationSymbolQueryEvaluator;
use super::cache::CompilationSymbolSemantics;
use super::clause_path::{ClauseInputs, resolve_access_clauses, resolve_group_clauses};
use super::environment::type_binder;
use super::surface::{declaration_callable_surface, declaration_child, declaration_syntax};
use crate::compilation::binder::symbol_query_contract_binding_error as query_contract;
use crate::compilation::trait_refinement::restated_access_clauses;
use crate::compilation::{SemanticDataKind, SemanticQueryViolation, SemanticSymbolCategory};
use crate::fact::SymbolQueryCache;

impl CompilationSymbolQueryEvaluator<CallableSignatureQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<CallableSignatureQuery> {
        &self.callable_signatures
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<CallableSignatureQuery>,
    ) -> BindingQueryResult<
        bray_diagnostics::DiagnosticResult<<CallableSignatureQuery as bray_symbols::SymbolQueryContract>::Value>,
    > {
        bind_callable_signature(context, request.owner())
    }
}

macro_rules! impl_declared_type_query {
    ($contract:ty, $cache:ident, $syntax:ty) => {
        impl CompilationSymbolQueryEvaluator<$contract> for CompilationSymbolSemantics {
            fn cache(&self) -> &SymbolQueryCache<$contract> {
                &self.$cache
            }

            fn bind(
                &self,
                context: &CompilationBindingContext<'_>,
                request: SymbolQueryRequest<$contract>,
            ) -> BindingQueryResult<
                bray_diagnostics::DiagnosticResult<<$contract as bray_symbols::SymbolQueryContract>::Value>,
            > {
                bind_declaration_type::<$syntax>(context, request.symbol(), |syntax| syntax.type_expression())
            }
        }
    };
}

impl CompilationSymbolQueryEvaluator<ConstantDeclaredTypeQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<ConstantDeclaredTypeQuery> {
        &self.constant_declared_types
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<ConstantDeclaredTypeQuery>,
    ) -> BindingQueryResult<
        bray_diagnostics::DiagnosticResult<<ConstantDeclaredTypeQuery as bray_symbols::SymbolQueryContract>::Value>,
    > {
        if let Some(property) = context
            .compilation()
            .available_compiler_known_symbols()
            .provider()
            .symbol_target_property(request.owner())
        {
            let ty = context
                .compilation()
                .target_property_type(property)
                .map_err(super::binding::binder_error)?;

            return Ok(DiagnosticResult::without_diagnostics(
                bray_symbols::TypeExpressionTemplate::Resolved(ty),
            ));
        }

        bind_declaration_type::<ConstantDeclarationSyntax>(context, request.symbol(), |syntax| syntax.type_expression())
    }
}

impl_declared_type_query!(StaticDeclaredTypeQuery, static_declared_types, StaticDeclarationSyntax);

impl CompilationSymbolQueryEvaluator<GenericConstParameterDeclaredTypeQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<GenericConstParameterDeclaredTypeQuery> {
        &self.generic_const_parameter_declared_types
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<GenericConstParameterDeclaredTypeQuery>,
    ) -> BindingQueryResult<
        bray_diagnostics::DiagnosticResult<
            <GenericConstParameterDeclaredTypeQuery as bray_symbols::SymbolQueryContract>::Value,
        >,
    > {
        let symbol = request.symbol();

        if let Some(address) = context.imported_semantic_address(symbol)? {
            return super::imported::imported_declared_type(context, address);
        }

        let parameter = GenericConstParameterSymbolId::try_from_any(symbol).ok_or_else(|| {
            query_contract(
                symbol,
                GenericConstParameterDeclaredTypeQuery::KIND,
                SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: SemanticSymbolCategory::GenericConstParameter,
                    actual: symbol.kind(),
                },
            )
        })?;

        let origin = context
            .symbols()
            .generic_const_parameter(parameter)
            .map(|parameter| parameter.origin())
            .ok_or_else(|| {
                query_contract(
                    symbol,
                    GenericConstParameterDeclaredTypeQuery::KIND,
                    SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
                )
            })?;

        // A source or built-in implementation infers a parameter that its header names without declaring.
        if context.symbols().symbol_key(symbol).is_some_and(|key| {
            matches!(
                key.data(),
                bray_symbols::SymbolKeyData::Synthesized(key)
                    if key.role() == bray_symbols::SynthesizedSymbolRole::InferredImplementationConstParameter
            )
        }) {
            return inferred_constant_parameter_type(context, parameter);
        }

        match origin {
            SymbolOrigin::Source => bind_declaration_type::<GenericConstParameterSyntax>(context, symbol, |syntax| {
                syntax.typed_identifier().type_expression()
            }),
            SymbolOrigin::CompilerKnown | SymbolOrigin::CompilerProvided => {
                let syntax = compiler_known_generic_const_parameter(context, parameter)?;

                type_binder(context, symbol)?.bind_type_expression(&syntax.typed_identifier().type_expression())
            }
            SymbolOrigin::Synthesized | SymbolOrigin::Imported => Err(query_contract(
                symbol,
                GenericConstParameterDeclaredTypeQuery::KIND,
                SemanticQueryViolation::Unsupported(SemanticDataKind::SymbolQuery(
                    GenericConstParameterDeclaredTypeQuery::KIND,
                )),
            )),
        }
    }
}

fn inferred_constant_parameter_type(
    context: &CompilationBindingContext<'_>,
    parameter: GenericConstParameterSymbolId,
) -> BindingQueryResult<DiagnosticResult<bray_symbols::TypeExpressionTemplate>> {
    let record = context
        .symbols()
        .generic_const_parameter(parameter)
        .expect("inferred constant parameter retains its symbol");

    let owner = ImplementationSymbolId::try_from_any(record.owner().symbol())
        .expect("inferred constant parameter belongs to an implementation");

    let subject = context.resolve_symbol_query(SymbolQueryRequest::<ImplementationSubjectQuery>::new(owner))?;

    let application =
        context.resolve_symbol_query(SymbolQueryRequest::<ImplementedTraitApplicationQuery>::new(owner))?;

    let mut diagnostics = subject.diagnostics().merged(application.diagnostics());

    let occurrences = subject.value().ty().constant_expressions().into_iter().chain(
        application
            .value()
            .iter()
            .flat_map(|application| application.constant_expressions()),
    );

    for occurrence in occurrences {
        if !infers_constant_parameter(context, record, occurrence.key().syntax()) {
            continue;
        }

        let ty = match occurrence.expected_type() {
            bray_symbols::ConstantExpressionExpectedType::Resolved(ty) => {
                bray_symbols::TypeExpressionTemplate::Resolved(ty)
            }
            bray_symbols::ConstantExpressionExpectedType::GenericParameter(expected) => {
                let result = context.resolve_symbol_query(SymbolQueryRequest::<
                    GenericConstParameterDeclaredTypeQuery,
                >::new(expected))?;

                diagnostics = diagnostics.merged(result.diagnostics());

                result.value().clone()
            }
        };

        return Ok(DiagnosticResult::new(ty, diagnostics));
    }

    // Types in a header with a syntax error can leave out the place where the parameter gets its type.
    assert!(
        diagnostics.has_errors() || context.symbols().symbol_is_recovered(owner.into_any()) == Some(true),
        "inferred constant parameter must retain a typed header occurrence"
    );

    let ty = context
        .semantic_values()
        .intern_type(bray_symbols::TypeData::Error)
        .expect("error type is a valid semantic value");

    Ok(DiagnosticResult::new(
        bray_symbols::TypeExpressionTemplate::Resolved(ty),
        diagnostics,
    ))
}

/// Returns whether a constant expression in a type is a place where an implementation infers a constant parameter. A
/// source implementation records those places. A built-in implementation infers the parameter wherever its catalog
/// surface writes the parameter's name, as in `[T; N]`.
fn infers_constant_parameter(
    context: &CompilationBindingContext<'_>,
    parameter: &bray_symbols::GenericConstParameterSymbol,
    syntax: bray_declarations::SyntaxAnchor,
) -> bool {
    if !syntax.source_id().is_generated() {
        return parameter.inference_sources().iter().any(|source| {
            source.source_id() == syntax.source_id() && syntax.full_range().contains_range(source.full_range())
        });
    }

    let source = context.compilation().anchor_source(syntax);
    let written = source.text_slice(syntax.text_range(source));

    parameter.inferred_name().is_some_and(|name| written == Some(name.as_str()))
}

fn compiler_known_generic_const_parameter(
    context: &CompilationBindingContext<'_>,
    symbol: GenericConstParameterSymbolId,
) -> BindingQueryResult<GenericConstParameterSyntax> {
    let parameter = context.symbols().generic_const_parameter(symbol).ok_or_else(|| {
        query_contract(
            symbol.into(),
            GenericConstParameterDeclaredTypeQuery::KIND,
            SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
        )
    })?;

    let owner = parameter.owner().symbol();

    let ordinal = usize::try_from(parameter.ordinal()).map_err(|_| {
        crate::compilation::binder::semantic_contract_binding_error(
            crate::compilation::SemanticQueryContext::Symbol(symbol.into()),
            crate::compilation::SemanticQueryViolation::CountOverflow {
                data: crate::compilation::SemanticDataKind::GenericSubstitution,
                value: u64::from(parameter.ordinal()),
            },
        )
    })?;

    super::surface::with_declaration_root(context, owner, |root| {
        let mut parameter = None;
        let mut current = 0_usize;

        walk_direct_child_nodes(&root, |child| {
            if child.kind() != SyntaxKind::GenericParameterList {
                return SyntaxWalkControl::Continue;
            }

            walk_direct_child_nodes(&child, |candidate| {
                if !matches!(
                    candidate.kind(),
                    SyntaxKind::GenericTypeParameter | SyntaxKind::GenericConstParameter
                ) {
                    return SyntaxWalkControl::Continue;
                }

                if current == ordinal {
                    parameter = candidate.cast::<GenericConstParameterSyntax>();

                    return SyntaxWalkControl::Stop;
                }

                current = current.saturating_add(1);

                SyntaxWalkControl::Continue
            });

            if parameter.is_some() {
                SyntaxWalkControl::Stop
            } else {
                SyntaxWalkControl::Continue
            }
        });

        parameter.ok_or_else(|| {
            query_contract(
                symbol.into(),
                GenericConstParameterDeclaredTypeQuery::KIND,
                SemanticQueryViolation::CountMismatch {
                    data: SemanticDataKind::GenericSubstitution,
                    expected: ordinal.saturating_add(1),
                    actual: current,
                },
            )
        })
    })
}

impl_declared_type_query!(
    TraitConstantMemberDeclaredTypeQuery,
    trait_constant_member_declared_types,
    TraitConstantMemberDeclarationSyntax
);

impl_declared_type_query!(
    TraitConstantFulfillmentDeclaredTypeQuery,
    trait_constant_fulfillment_declared_types,
    ConstantDeclarationSyntax
);

impl_declared_type_query!(
    CallableContractTypeQuery,
    callable_contract_types,
    CallableContractDeclarationSyntax
);

impl_declared_type_query!(StructFieldTypeQuery, struct_field_types, StructFieldDeclarationSyntax);

impl_declared_type_query!(UnionPayloadFieldTypeQuery, union_payload_field_types, UnionPayloadFieldSyntax);

fn bind_declaration_type<T>(
    context: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
    type_expression: impl FnOnce(T) -> TypeExpressionSyntax,
) -> BindingQueryResult<DiagnosticResult<bray_symbols::TypeExpressionTemplate>>
where
    T: bray_syntax::SyntaxCast,
{
    if let Some(address) = context.imported_semantic_address(symbol)? {
        return super::imported::imported_declared_type(context, address);
    }

    let syntax = declaration_syntax::<T>(context, symbol)?;
    let type_expression = type_expression(syntax);

    type_binder(context, symbol)?.bind_type_expression(&type_expression)
}

macro_rules! impl_type_member_value_query {
    ($contract:ty, $cache:ident) => {
        impl CompilationSymbolQueryEvaluator<$contract> for CompilationSymbolSemantics {
            fn cache(&self) -> &SymbolQueryCache<$contract> {
                &self.$cache
            }

            fn bind(
                &self,
                context: &CompilationBindingContext<'_>,
                request: SymbolQueryRequest<$contract>,
            ) -> BindingQueryResult<
                bray_diagnostics::DiagnosticResult<<$contract as bray_symbols::SymbolQueryContract>::Value>,
            > {
                bind_type_member_value::<$contract>(context, request.symbol())
            }
        }
    };
}

impl_type_member_value_query!(InherentTypeMemberValueQuery, inherent_type_member_values);

impl_type_member_value_query!(TraitTypeFulfillmentValueQuery, trait_type_fulfillment_values);

fn bind_type_member_value<C>(
    context: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
) -> BindingQueryResult<bray_diagnostics::DiagnosticResult<<C as bray_symbols::SymbolQueryContract>::Value>>
where
    C: SymbolQueryContract<Value = bray_symbols::TypeExpressionTemplate>,
{
    if let Some(address) = context.imported_semantic_address(symbol)? {
        return super::imported::imported_declared_type(context, address);
    }

    let syntax = declaration_syntax::<ImplementationTypeMemberBindingSyntax>(context, symbol)?;

    type_binder(context, symbol)?.bind_type_expression(&syntax.type_expression())
}

impl CompilationSymbolQueryEvaluator<ImplementationSubjectQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<ImplementationSubjectQuery> {
        &self.implementation_subjects
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<ImplementationSubjectQuery>,
    ) -> BindingQueryResult<
        bray_diagnostics::DiagnosticResult<<ImplementationSubjectQuery as bray_symbols::SymbolQueryContract>::Value>,
    > {
        let symbol = request.symbol();

        if let Some(address) = context.imported_semantic_address(symbol)? {
            let imported = super::imported::imported_implementation(context, address)?;

            return Ok(imported.map(|implementation| {
                ImplementationSubjectTemplate::new(bray_symbols::TypeExpressionTemplate::Resolved(
                    implementation.subject().ty(),
                ))
            }));
        }

        let syntax = declaration_child::<ImplementationSubjectSyntax>(context, symbol)?;
        let result = type_binder(context, symbol)?.bind_implementation_subject(&syntax)?;

        Ok(result.map(ImplementationSubjectTemplate::new))
    }
}

impl CompilationSymbolQueryEvaluator<ImplementedTraitApplicationQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<ImplementedTraitApplicationQuery> {
        &self.implemented_traits
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<ImplementedTraitApplicationQuery>,
    ) -> BindingQueryResult<
        bray_diagnostics::DiagnosticResult<
            <ImplementedTraitApplicationQuery as bray_symbols::SymbolQueryContract>::Value,
        >,
    > {
        let symbol = request.symbol();

        if let Some(address) = context.imported_semantic_address(symbol)? {
            return super::imported::imported_implemented_trait_application(context, address);
        }

        if let ImplementationSymbolId::Inherent(id) = request.owner() {
            context.symbols.inherent_implementation(id).ok_or_else(|| {
                query_contract(
                    symbol,
                    ImplementedTraitApplicationQuery::KIND,
                    SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
                )
            })?;

            return Ok(DiagnosticResult::without_diagnostics(None));
        }

        let syntax = declaration_child::<TraitApplicationSyntax>(context, symbol)?;
        let binder = type_binder(context, symbol)?;

        binder.bind_trait_application(&syntax)
    }
}

impl CompilationSymbolQueryEvaluator<RefinedTraitApplicationQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<RefinedTraitApplicationQuery> {
        &self.refined_traits
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<RefinedTraitApplicationQuery>,
    ) -> BindingQueryResult<
        bray_diagnostics::DiagnosticResult<<RefinedTraitApplicationQuery as bray_symbols::SymbolQueryContract>::Value>,
    > {
        let symbol = request.symbol();

        if let Some(address) = context.imported_semantic_address(symbol)? {
            return super::imported::imported_refined_trait_application(context, address);
        }

        let syntax = super::surface::with_declaration_root(context, symbol, |root| {
            Ok(root
                .cast::<bray_syntax::TraitDeclarationSyntax>()
                .and_then(|declaration| declaration.refined_trait_application()))
        })?;

        let Some(syntax) = syntax else {
            return Ok(DiagnosticResult::without_diagnostics(None));
        };

        type_binder(context, symbol)?.bind_trait_application(&syntax)
    }
}

impl CompilationSymbolQueryEvaluator<ImplementationCoherenceQuery> for CompilationSymbolSemantics {
    fn cache(&self) -> &SymbolQueryCache<ImplementationCoherenceQuery> {
        &self.implementation_coherence
    }

    fn bind(
        &self,
        context: &CompilationBindingContext<'_>,
        request: SymbolQueryRequest<ImplementationCoherenceQuery>,
    ) -> BindingQueryResult<
        bray_diagnostics::DiagnosticResult<<ImplementationCoherenceQuery as bray_symbols::SymbolQueryContract>::Value>,
    > {
        let owner = request.owner();

        if let Some(address) = context.imported_semantic_address(owner.into_any())? {
            let imported = super::imported::imported_implementation(context, address)?;

            return Ok(imported.map(|implementation| {
                ImplementationCoherenceKey::new(implementation.subject().ty(), implementation.trait_application())
            }));
        }

        let subject = context.resolve_symbol_query(SymbolQueryRequest::<ImplementationSubjectQuery>::new(owner))?;

        let trait_application =
            context.resolve_symbol_query(SymbolQueryRequest::<ImplementedTraitApplicationQuery>::new(owner))?;

        let checked = context
            .compilation()
            .checked_constant_terms_for_occurrences(
                subject.value().ty().constant_expressions().into_iter().chain(
                    trait_application
                        .value()
                        .iter()
                        .flat_map(|application| application.constant_expressions()),
                ),
                context.cancellation(),
            )
            .map_err(bray_binder::BindingQueryError::Upstream)?;

        let mut diagnostics = subject
            .diagnostics()
            .merged(trait_application.diagnostics())
            .merged(checked.diagnostics());

        let subject = bray_checker::resolve_type_expression_template(
            context.semantic_values(),
            subject.value().ty(),
            checked.value(),
        )
        .ok_or_else(|| {
            query_contract(
                owner.into_any(),
                ImplementationCoherenceQuery::KIND,
                SemanticQueryViolation::Missing(SemanticDataKind::Type),
            )
        })?;

        let trait_application = match trait_application.value() {
            Some(application) => {
                let application = bray_checker::resolve_trait_application_template(
                    context.semantic_values(),
                    application,
                    checked.value(),
                )
                .expect("checked implementation retains its trait application");

                let checker = crate::compilation::checker::CompilationCheckerContext::new(*context);
                let mut normalizer = bray_checker::TypeNormalizer::new(&checker, None);

                let application = normalizer.normalize_trait_application(application).map_err(|error| {
                    bray_binder::BindingQueryError::Upstream(crate::fact::FactQueryError::from(error))
                })?;

                diagnostics.extend(normalizer.take_diagnostics());

                Some(application)
            }
            None => None,
        };

        // Nothing implements a refinement or the copy contract. Without its trait the implementation takes no part in
        // selection.
        let problem = match trait_application {
            Some(application) => {
                let definition = context.semantic_values().trait_application_data(application).definition();

                if crate::compilation::trait_refinement::refined_trait_application(context, definition)?.is_some() {
                    Some((
                        bray_diagnostics::DiagnosticKind::CheckingRefinementImplemented,
                        bray_diagnostics::DiagnosticLabelKind::NamedRefinement,
                        bray_diagnostics::DiagnosticNoteKind::ImplementRefinedTrait,
                    ))
                } else if context
                    .compilation()
                    .is_copyable_trait(definition)
                    .map_err(bray_binder::BindingQueryError::Upstream)?
                {
                    Some((
                        bray_diagnostics::DiagnosticKind::CheckingCopyContractImplemented,
                        bray_diagnostics::DiagnosticLabelKind::CopyContractImplemented,
                        bray_diagnostics::DiagnosticNoteKind::DeclareCopyDirective,
                    ))
                } else {
                    None
                }
            }
            None => None,
        };

        let trait_application = match problem {
            Some((kind, label, note)) => {
                let syntax = declaration_child::<TraitApplicationSyntax>(context, owner.into_any())?;

                let source = bray_syntax::SourceSyntaxNode::source(&syntax).span(syntax.range());

                diagnostics.add(
                    bray_diagnostics::Diagnostic::new(kind, bray_diagnostics::SeverityKind::Error)
                        .with_primary_span(source)
                        .with_label(bray_diagnostics::DiagnosticLabel::primary(label, source))
                        .with_note(bray_diagnostics::DiagnosticNote::new(note)),
                );

                None
            }
            None => trait_application,
        };

        Ok(DiagnosticResult::new(
            ImplementationCoherenceKey::new(subject, trait_application),
            diagnostics,
        ))
    }
}

/// Returns the clauses of a callable where the static guard at `guard` holds. They allow what its declaration and each
/// `when(...)` group on the way to that guard all allow.
pub(in crate::compilation) fn guarded_access_clauses(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
    guard: bray_declarations::SyntaxAnchor,
) -> BindingQueryResult<bray_symbols::AccessClauses> {
    let signature = context.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))?;
    let inputs = ClauseInputs::of_signature(signature.value(), context.semantic_values);
    let groups = super::surface::guarded_access_path_clauses(context, callable.into_any(), guard)?;

    // The query of the signature reports an entry that names nothing.
    let mut reported = bray_diagnostics::DiagnosticBag::new();

    resolve_group_clauses(
        context,
        callable.into_any(),
        &inputs,
        signature.value().clauses(),
        groups,
        &mut reported,
    )
}

fn bind_callable_signature(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
) -> BindingQueryResult<
    bray_diagnostics::DiagnosticResult<<CallableSignatureQuery as bray_symbols::SymbolQueryContract>::Value>,
> {
    let symbol = callable.into_any();

    if let Some(address) = context.imported_semantic_address(symbol)? {
        return super::imported::imported_callable_signature(context, address);
    }

    let (parameters, receiver) = context.symbols.callable_parameters_and_receiver(callable).ok_or_else(|| {
        query_contract(
            symbol,
            CallableSignatureQuery::KIND,
            SemanticQueryViolation::Missing(SemanticDataKind::CallableSignature),
        )
    })?;

    let surface = declaration_callable_surface(context, symbol)?;

    let result = type_binder(context, symbol)?.bind_callable_signature(
        callable,
        parameters,
        receiver,
        &surface.parameters,
        surface.result.as_ref(),
        surface.qualifiers,
    )?;

    let native_body = if let CallableSymbolId::Function(function) = callable {
        let compilation = context.compilation();

        let platform = crate::compilation::foreign::platform::platform_service_role(compilation, function)
            .map_err(super::binding::binder_error)?;

        let runtime = crate::compilation::foreign::runtime::runtime_role(compilation, function)
            .map_err(super::binding::binder_error)?;

        platform.is_some()
            || runtime.is_some_and(|role| bray_runtime_interface::NativeEntryKind::for_runtime_role(role).is_none())
    } else {
        false
    };

    let (mut signature, mut diagnostics) = result.into_parts();

    let is_constant = signature
        .constness(context.semantic_values)
        .is_ok_and(|constness| constness == CallableConstness::Constant);

    // Securing cleanup capacity can fail, so `const` implies nothing about a call whose result can need it.
    if is_constant
        && context
            .compilation()
            .declares_owner_with_capacity(signature.result(), context.cancellation())
            .map_err(super::binding::binder_error)?
    {
        signature = signature
            .with_body_execution_properties(context.semantic_values, surface.stated_properties)
            .map_err(BindingQueryError::SemanticValue)?;
    }

    let (access_paths, clause_diagnostics) = surface.access_paths.into_parts();

    diagnostics.add_range(clause_diagnostics);

    let inputs = ClauseInputs::of_signature(&signature, context.semantic_values);

    let clauses = resolve_access_clauses(
        context,
        symbol,
        &inputs,
        &bray_symbols::AccessClauses::default().with_foreign(surface.is_foreign),
        &access_paths,
        &mut diagnostics,
    )?;

    let clauses = match callable {
        CallableSymbolId::TraitMember(member) => restated_access_clauses(context, member, clauses)?,
        _ => clauses,
    };

    // The groups that limit a call only sometimes are resolved where their guards hold. Here they only report errors.
    for groups in surface.group_access_paths {
        resolve_group_clauses(context, symbol, &inputs, &clauses, groups, &mut diagnostics)?;
    }

    let invocation = if surface.has_body && !native_body {
        bray_symbols::CallableInvocation::Bray
    } else {
        signature.invocation()
    };

    Ok(DiagnosticResult::new(
        signature
            .with_body(surface.has_body)
            .with_invocation(invocation)
            .with_clauses(clauses),
        diagnostics,
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_binder::{BindingQueryError, SymbolQueryProvider};
    use bray_diagnostics::DiagnosticKind;
    use bray_symbols::{
        AnySymbolId, BorrowKind, CallableAbi, CallableContractTypeQuery, CallableExecution, CallableSignatureQuery,
        CallableSymbolId, ConstantDeclaredTypeQuery, ConstantExpressionExpectedType, ConstantExpressionOccurrence,
        GenericArgument, GenericArgumentTemplate, GenericConstParameterDeclaredTypeQuery, ImplementationSubjectQuery,
        ImplementationSymbolId, ImplementedTraitApplicationQuery, InherentTypeMemberValueQuery, NamedTypeSymbolId,
        ReceiverMode, StructSymbolId, SymbolOrigin, SymbolQueryRequest, TraitConstantFulfillmentDeclaredTypeQuery,
        TraitConstantMemberDeclaredTypeQuery, TraitTypeFulfillmentValueQuery, TypeData, TypeExpressionTemplate,
        UnionPayloadFieldTypeQuery,
    };
    use bray_syntax::SyntaxKind;

    use crate::compilation::binder::symbol::test_support::{
        binding_context, resolved_query, resolved_type, source_id, type_data,
    };
    use crate::fact::CancellationToken;
    use crate::test_support::{compilation, symbol_graph};

    const SOURCE: &str = r#"module app;

const enabled: bool = true;

callable Transform =
    @abi(system) func(value: bool) -> bool;

struct Fixed<const count: usize>
{
}

struct Holder
{
    value: bool;
    default_box: box bool;
    explicit_box: box[Heap] bool;
    grouped: (bool);
    tuple: (bool,);
    slice: [bool];
    array: [bool; 4];
    trait_view: view Provides;
    fixed: Fixed<4>;

    construct(value: bool) -> Self
    {
    }

    async finalize()
    {
    }

    destruct()
    {
    }

    consume mut enter() -> bool
    {
        return true;
    }

    exit(pos lease: bool)
    {
    }
}

union Choice
{
    Value(value: bool);
}

trait Provides
{
    const enabled: bool;
    type Item;
    func get() -> bool;
    async finalize();
    destruct();
    consume enter() -> bool;
    exit(pos lease: bool);
}

impl Holder(Provides)
{
    const enabled: bool = true;
    type Item = bool;

    func get() -> bool
    {
        return true;
    }

    consume enter() -> bool
    {
        return true;
    }

    exit(pos lease: bool)
    {
    }
}

impl Holder
{
    type Local = bool;
}

@abi(c)
func identity<T>(value: T) -> T
{
    return value;
}
"#;

    #[test]
    fn nested_borrow_annotations_bind_each_capability() {
        for (ty, kinds) in [
            ("&&bool", vec![BorrowKind::Shared, BorrowKind::Shared]),
            ("&&mut bool", vec![BorrowKind::Shared, BorrowKind::Mutable]),
            ("&mut &bool", vec![BorrowKind::Mutable, BorrowKind::Shared]),
            ("&mut &mut bool", vec![BorrowKind::Mutable, BorrowKind::Mutable]),
            ("&&&&bool", vec![BorrowKind::Shared; 4]),
        ] {
            let source = format!(
                r#"
                module app;

                func borrow_slot(pos first: &bool, second: {ty}) -> {ty}
                {{
                    return second;
                }}
            "#
            );

            let compilation = compilation(&source);
            let symbols = symbol_graph(&compilation);
            let cancellation = CancellationToken::new();
            let context = binding_context(&compilation, &cancellation);

            let function = source_id(symbols.functions(), |symbol| symbol.origin(), |symbol| symbol.id());

            let signature = resolved_query(
                &context,
                SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(function)),
            );

            assert!(signature.diagnostics().is_empty(), "{ty}: {:?}", signature.diagnostics());

            let callable_type = type_data(&compilation, signature.value().callable_type());

            let TypeData::Callable(callable) = callable_type else {
                panic!("expected callable");
            };

            assert_eq!(callable.parameters()[1].ty(), callable.result());

            let mut target = callable.result();

            for expected in kinds {
                let data = type_data(&compilation, target);

                let TypeData::Borrow { kind, target: inner } = data else {
                    panic!("expected borrow: {data:?}");
                };

                assert_eq!(*kind, expected);
                target = *inner;
            }
        }
    }

    #[test]
    fn source_declaration_types_and_signatures_bind_and_publish_once() {
        let compilation = compilation(SOURCE);
        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let function = source_id(symbols.functions(), |symbol| symbol.origin(), |symbol| symbol.id());

        let signature_request = SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(function));

        let first_signature = resolved_query(&binding_context, signature_request);
        let second_signature = resolved_query(&binding_context, signature_request);

        assert!(Arc::ptr_eq(&first_signature, &second_signature));
        assert!(first_signature.diagnostics().is_empty());

        let [parameter] = first_signature.value().parameters() else {
            panic!("generic source function must retain one parameter");
        };

        let callable_type = type_data(&compilation, first_signature.value().callable_type());

        let TypeData::Callable(callable) = callable_type else {
            panic!("source function must retain its callable type");
        };

        let [callable_parameter] = callable.parameters() else {
            panic!("generic source function must retain one callable parameter type");
        };

        assert!(matches!(
            type_data(&compilation, callable_parameter.ty()),
            TypeData::TypeParameter(_)
        ));

        assert_eq!(callable_parameter.ty(), callable.result());

        let Some(function_symbol) = symbols.function(function) else {
            panic!("source function must remain in the symbol graph");
        };

        assert_eq!(*parameter, function_symbol.parameters()[0]);

        assert!(matches!(
            callable_type,
            TypeData::Callable(callable) if callable.abi() == CallableAbi::C
        ));

        let callable_contract = source_id(symbols.callable_contracts(), |symbol| symbol.origin(), |symbol| symbol.id());

        let callable_contract_type = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableContractTypeQuery>::new(callable_contract),
        );

        assert!(matches!(
            type_data(&compilation, callable_contract_type.value()),
            TypeData::Callable(callable) if callable.abi() == CallableAbi::System
        ));

        let constant = source_id(symbols.constants(), |symbol| symbol.origin(), |symbol| symbol.id());

        let constant_type =
            resolved_query(&binding_context, SymbolQueryRequest::<ConstantDeclaredTypeQuery>::new(constant));

        assert!(matches!(type_data(&compilation, constant_type.value()), TypeData::Named { .. }));

        let field = source_id(symbols.struct_fields(), |symbol| symbol.origin(), |symbol| symbol.id());

        let field_type = resolved_query(
            &binding_context,
            SymbolQueryRequest::<bray_symbols::StructFieldTypeQuery>::new(field),
        );

        assert!(matches!(type_data(&compilation, field_type.value()), TypeData::Named { .. }));

        let payload = source_id(symbols.union_payload_fields(), |symbol| symbol.origin(), |symbol| symbol.id());

        let payload_type =
            resolved_query(&binding_context, SymbolQueryRequest::<UnionPayloadFieldTypeQuery>::new(payload));

        assert!(matches!(type_data(&compilation, payload_type.value()), TypeData::Named { .. }));
    }

    #[test]
    fn implementation_subjects_bind_inferred_type_parameter_ids() {
        let compilation = compilation(concat!(
            "module app;\n",
            "struct Buffer<T>\n",
            "{\n",
            "}\n",
            "impl Buffer<T>\n",
            "{\n",
            "}\n",
        ));

        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let implementation = source_id(
            symbols.inherent_implementations(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let Some(implementation_symbol) = symbols.inherent_implementation(implementation) else {
            panic!("implementation ID should resolve");
        };

        let [parameter] = implementation_symbol.generic_type_parameters() else {
            panic!("implementation should publish one inferred type parameter");
        };

        let subject = resolved_query(
            &binding_context,
            SymbolQueryRequest::<ImplementationSubjectQuery>::new(ImplementationSymbolId::from(implementation)),
        );

        let subject_type = type_data(&compilation, subject.value().ty());

        let TypeData::Named { substitution, .. } = subject_type else {
            panic!("implementation subject should resolve its generic application");
        };

        let values = match compilation.semantic_value_store() {
            Ok(values) => values,
            Err(error) => panic!("semantic value store should be available: {error:?}"),
        };

        let substitution = values.generic_substitution_data(*substitution);

        let [binding] = substitution.bindings() else {
            panic!("implementation subject should bind one generic argument");
        };

        let GenericArgument::Type(argument) = binding.argument() else {
            panic!("implementation subject argument should be a type");
        };

        assert_eq!(type_data(&compilation, argument), &TypeData::TypeParameter(*parameter));

        assert!(subject.diagnostics().is_empty());
    }

    #[test]
    fn implementation_subjects_bind_a_bare_inferred_type_parameter() {
        let compilation = compilation(concat!(
            "module app;\n",
            "trait Extension\n",
            "{\n",
            "}\n",
            "impl DefaultExtension = Subject(Extension)\n",
            "{\n",
            "}\n",
        ));

        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let implementation = source_id(
            symbols.named_trait_implementations(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let subject = resolved_query(
            &binding_context,
            SymbolQueryRequest::<ImplementationSubjectQuery>::new(ImplementationSymbolId::from(implementation)),
        );

        let subject_type = type_data(&compilation, subject.value().ty());

        let TypeData::TypeParameter(parameter) = subject_type else {
            panic!("bare implementation subject must resolve as its inferred parameter");
        };

        let Some(implementation) = symbols.named_trait_implementation(implementation) else {
            panic!("named implementation must resolve");
        };

        assert_eq!(implementation.generic_type_parameters(), &[*parameter]);
        assert!(subject.diagnostics().is_empty());
    }

    #[test]
    fn source_member_and_implementation_semantics_use_their_declared_surfaces() {
        let compilation = compilation(SOURCE);

        assert!(
            compilation.syntax_tree_result().diagnostics().is_empty(),
            "test source must parse without recovery: {:?}",
            compilation.syntax_tree_result().diagnostics()
        );

        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let member = source_id(symbols.trait_constant_members(), |symbol| symbol.origin(), |symbol| symbol.id());

        let member_type = resolved_query(
            &binding_context,
            SymbolQueryRequest::<TraitConstantMemberDeclaredTypeQuery>::new(member),
        );

        assert!(member_type.diagnostics().is_empty());

        let fulfillment = source_id(
            symbols.trait_constant_fulfillments(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let fulfillment_type = resolved_query(
            &binding_context,
            SymbolQueryRequest::<TraitConstantFulfillmentDeclaredTypeQuery>::new(fulfillment),
        );

        assert_eq!(member_type.value(), fulfillment_type.value());

        let type_fulfillment = source_id(
            symbols.trait_type_fulfillments(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let type_value = resolved_query(
            &binding_context,
            SymbolQueryRequest::<TraitTypeFulfillmentValueQuery>::new(type_fulfillment),
        );

        assert_eq!(member_type.value(), type_value.value());

        let inherent_type_member =
            source_id(symbols.inherent_type_members(), |symbol| symbol.origin(), |symbol| symbol.id());

        let inherent_type_value = resolved_query(
            &binding_context,
            SymbolQueryRequest::<InherentTypeMemberValueQuery>::new(inherent_type_member),
        );

        assert_eq!(member_type.value(), inherent_type_value.value());

        let inherent_implementation = source_id(
            symbols.inherent_implementations(),
            |symbol| symbol.origin(),
            |symbol| ImplementationSymbolId::from(symbol.id()),
        );

        let inherent_subject = resolved_query(
            &binding_context,
            SymbolQueryRequest::<ImplementationSubjectQuery>::new(inherent_implementation),
        );

        let inherent_trait = resolved_query(
            &binding_context,
            SymbolQueryRequest::<ImplementedTraitApplicationQuery>::new(inherent_implementation),
        );

        let inherent_subject_type = type_data(&compilation, inherent_subject.value().ty());

        assert!(
            matches!(inherent_subject_type, TypeData::Named { .. }),
            "unexpected inherent implementation subject: {inherent_subject_type:?}, diagnostics: {:?}",
            inherent_subject.diagnostics()
        );

        assert_eq!(*inherent_trait.value(), None);

        let implementation = source_id(
            symbols.unnamed_trait_implementations(),
            |symbol| symbol.origin(),
            |symbol| ImplementationSymbolId::from(symbol.id()),
        );

        let subject = resolved_query(
            &binding_context,
            SymbolQueryRequest::<ImplementationSubjectQuery>::new(implementation),
        );

        let implemented_trait = resolved_query(
            &binding_context,
            SymbolQueryRequest::<ImplementedTraitApplicationQuery>::new(implementation),
        );

        let subject_type = type_data(&compilation, subject.value().ty());

        assert!(
            matches!(subject_type, TypeData::Named { .. }),
            "unexpected implementation subject: {subject_type:?}, diagnostics: {:?}",
            subject.diagnostics()
        );

        assert!(implemented_trait.value().is_some());

        let callable_fulfillment = source_id(
            symbols.trait_callable_fulfillments(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(callable_fulfillment)),
        );

        assert!(signature.diagnostics().is_empty());
        assert!(signature.value().receiver().is_some());
    }

    #[test]
    fn source_lifecycle_signatures_share_callable_surface_binding() {
        let compilation = compilation(SOURCE);
        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let constructor = source_id(symbols.constructors(), |symbol| symbol.origin(), |symbol| symbol.id());

        let constructor_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(constructor)),
        );

        assert_eq!(constructor_signature.value().parameters().len(), 1);
        assert!(constructor_signature.value().receiver().is_none());

        assert!(matches!(
            type_data(&compilation, constructor_signature.value().result()),
            TypeData::ContextualSelf(_)
        ));

        let finalizer = source_id(symbols.finalizers(), |symbol| symbol.origin(), |symbol| symbol.id());

        let finalizer_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(finalizer)),
        );

        assert!(matches!(
            type_data(&compilation, finalizer_signature.value().callable_type()),
            TypeData::Callable(callable)
                if callable.execution() == CallableExecution::Asynchronous
        ));

        assert_eq!(
            finalizer_signature.value().receiver().map(|receiver| receiver.mode()),
            Some(ReceiverMode::Mutable)
        );

        let destructor = source_id(symbols.destructors(), |symbol| symbol.origin(), |symbol| symbol.id());

        let destructor_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(destructor)),
        );

        assert_eq!(
            destructor_signature.value().receiver().map(|receiver| receiver.mode()),
            Some(ReceiverMode::ConsumingMutable)
        );

        let scope_enter = source_id(symbols.scope_enters(), |symbol| symbol.origin(), |symbol| symbol.id());

        let scope_enter_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(scope_enter)),
        );

        assert_eq!(
            scope_enter_signature.value().receiver().map(|receiver| receiver.mode()),
            Some(ReceiverMode::ConsumingMutable)
        );

        let scope_exit = source_id(symbols.scope_exits(), |symbol| symbol.origin(), |symbol| symbol.id());

        let scope_exit_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(scope_exit)),
        );

        assert!(scope_exit_signature.value().receiver().is_none());

        let trait_finalizer = source_id(
            symbols.trait_finalizer_requirements(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let trait_finalizer_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(trait_finalizer)),
        );

        assert_eq!(
            trait_finalizer_signature.value().receiver().map(|receiver| receiver.mode()),
            Some(ReceiverMode::Mutable)
        );

        let trait_destructor = source_id(
            symbols.trait_destructor_requirements(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let trait_destructor_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(trait_destructor)),
        );

        assert_eq!(
            trait_destructor_signature.value().receiver().map(|receiver| receiver.mode()),
            Some(ReceiverMode::ConsumingMutable)
        );

        let trait_scope_enter = source_id(
            symbols.trait_scope_enter_requirements(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let trait_scope_enter_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(trait_scope_enter)),
        );

        assert_eq!(
            trait_scope_enter_signature.value().receiver().map(|receiver| receiver.mode()),
            Some(ReceiverMode::Consuming)
        );

        let trait_scope_exit = source_id(
            symbols.trait_scope_exit_requirements(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let trait_scope_exit_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(trait_scope_exit)),
        );

        assert!(trait_scope_exit_signature.value().receiver().is_none());

        let trait_scope_enter_fulfillment = source_id(
            symbols.trait_scope_enter_fulfillments(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let trait_scope_enter_fulfillment_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(trait_scope_enter_fulfillment)),
        );

        assert_eq!(
            trait_scope_enter_fulfillment_signature
                .value()
                .receiver()
                .map(|receiver| receiver.mode()),
            Some(ReceiverMode::Consuming)
        );

        let trait_scope_exit_fulfillment = source_id(
            symbols.trait_scope_exit_fulfillments(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let trait_scope_exit_fulfillment_signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(trait_scope_exit_fulfillment)),
        );

        assert!(trait_scope_exit_fulfillment_signature.value().receiver().is_none());
    }

    #[test]
    fn source_type_forms_retain_structural_type_templates() {
        let compilation = compilation(SOURCE);
        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let fields = symbols
            .struct_fields()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let [
            value,
            default_box,
            explicit_box,
            grouped,
            tuple,
            slice,
            array,
            trait_view,
            fixed,
        ] = fields.as_slice()
        else {
            panic!("test source must contain all structural type-form fields: {fields:?}");
        };

        let field_type = |field: &bray_symbols::StructFieldSymbol| {
            resolved_query(
                &binding_context,
                SymbolQueryRequest::<bray_symbols::StructFieldTypeQuery>::new(field.id()),
            )
            .value()
            .clone()
        };

        let value = field_type(value);
        let default_box = field_type(default_box);
        let explicit_box = field_type(explicit_box);
        let grouped = field_type(grouped);
        let tuple = field_type(tuple);
        let slice = field_type(slice);
        let array = field_type(array);
        let trait_view = field_type(trait_view);
        let fixed = field_type(fixed);

        assert_eq!(default_box, explicit_box);
        assert_eq!(grouped, value);

        let value = resolved_type(&value);

        assert!(matches!(
            type_data(&compilation, &default_box),
            TypeData::OwnedIndirection { storage, target }
                if *target == value
                    && matches!(type_data(&compilation, *storage), TypeData::Named { .. })
        ));

        assert!(matches!(
            type_data(&compilation, &tuple),
            TypeData::Tuple(elements) if elements.as_ref() == [value]
        ));

        assert!(matches!(
            type_data(&compilation, &slice),
            TypeData::Slice(element) if *element == value
        ));

        let TypeExpressionTemplate::Array { element, length } = array else {
            panic!("array type must retain its source length occurrence");
        };

        assert_eq!(resolved_type(&element), value);

        assert!(matches!(length.expected_type(), ConstantExpressionExpectedType::Resolved(_)));

        assert!(matches!(type_data(&compilation, &trait_view), TypeData::TraitView(_)));

        let TypeExpressionTemplate::Named { arguments, .. } = fixed else {
            panic!("constant generic application must remain a named type template");
        };

        assert!(matches!(arguments.as_ref(), [GenericArgumentTemplate::Constant(_)]));
    }

    #[test]
    fn source_constant_type_forms_preserve_stable_expression_occurrences() {
        let compilation = compilation(
            r#"module app;

struct Fixed<const count: usize>
{
}

struct Values<const count: usize>
{
    symbolic_array: [bool; count];
    symbolic_application: Fixed<count>;
    target_sensitive_application: Fixed<4>;
    compound_application: Fixed<count + 1>;
    direct_array: [bool; 4];
}
"#,
        );

        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let fields = symbols
            .struct_fields()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let [
            symbolic_array,
            symbolic_application,
            target_sensitive_application,
            compound_application,
            direct_array,
        ] = fields.as_slice()
        else {
            panic!("test source must contain five source fields: {fields:?}");
        };

        let field_type = |field: &bray_symbols::StructFieldSymbol| {
            resolved_query(
                &binding_context,
                SymbolQueryRequest::<bray_symbols::StructFieldTypeQuery>::new(field.id()),
            )
            .value()
            .clone()
        };

        let symbolic_length = array_length(&field_type(symbolic_array));
        let symbolic_argument = constant_argument(&field_type(symbolic_application));
        let literal_argument = constant_argument(&field_type(target_sensitive_application));
        let compound_argument = constant_argument(&field_type(compound_application));
        let direct_length = array_length(&field_type(direct_array));

        assert_constant_occurrence(
            &compilation,
            symbolic_length,
            symbolic_array.id().into(),
            SyntaxKind::Expression,
            "count",
        );

        assert_constant_occurrence(
            &compilation,
            symbolic_argument,
            symbolic_application.id().into(),
            SyntaxKind::TypeExpression,
            "count",
        );

        assert_constant_occurrence(
            &compilation,
            literal_argument,
            target_sensitive_application.id().into(),
            SyntaxKind::Expression,
            "4",
        );

        assert_constant_occurrence(
            &compilation,
            compound_argument,
            compound_application.id().into(),
            SyntaxKind::Expression,
            "count + 1",
        );

        assert_constant_occurrence(
            &compilation,
            direct_length,
            direct_array.id().into(),
            SyntaxKind::Expression,
            "4",
        );

        assert_eq!(symbolic_argument.expected_type(), literal_argument.expected_type());

        assert_eq!(symbolic_argument.expected_type(), compound_argument.expected_type());

        assert!(matches!(
            symbolic_argument.expected_type(),
            ConstantExpressionExpectedType::GenericParameter(_)
        ));

        assert!(matches!(
            symbolic_length.expected_type(),
            ConstantExpressionExpectedType::Resolved(_)
        ));

        assert_eq!(symbolic_length.expected_type(), direct_length.expected_type());

        assert_ne!(symbolic_length.key(), direct_length.key());

        let parameter = source_id(
            symbols.generic_const_parameters(),
            |symbol| symbol.origin(),
            |symbol| symbol.id(),
        );

        let declared_type = resolved_query(
            &binding_context,
            SymbolQueryRequest::<GenericConstParameterDeclaredTypeQuery>::new(parameter),
        );

        assert!(declared_type.diagnostics().is_empty());

        let usize_symbol = symbols
            .compiler_known_provider()
            .role_registry()
            .representation_symbol::<StructSymbolId>(bray_compiler_known::RepresentationRole::ScalarUsize)
            .unwrap_or_else(|| panic!("compiler-known usize must be available"));

        assert!(matches!(
            type_data(&compilation, declared_type.value()),
            TypeData::Named {
                definition: NamedTypeSymbolId::Struct(definition),
                ..
            } if *definition == usize_symbol
        ));
    }

    #[test]
    fn source_type_valued_member_projection_retains_subject_trait_and_member_identity() {
        let compilation = compilation(
            r#"module app;

trait Provides
{
    type Item;
}

struct Subject
{
}

struct Uses
{
    projected: Subject(Provides).Item;
}

impl Subject(Provides)
{
    type Item = bool;
}
"#,
        );

        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let field = source_id(symbols.struct_fields(), |symbol| symbol.origin(), |symbol| symbol.id());

        let result = resolved_query(
            &binding_context,
            SymbolQueryRequest::<bray_symbols::StructFieldTypeQuery>::new(field),
        );

        assert!(result.diagnostics().is_empty());

        let projection = type_data(&compilation, result.value());

        let TypeData::TypeValuedMemberProjection { subject, application, member } = projection else {
            panic!("qualified type-valued member must retain projection identity");
        };

        assert!(matches!(type_data(&compilation, *subject), TypeData::Named { .. }));

        compilation
            .semantic_value_store()
            .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}"))
            .trait_application_data(*application);

        assert_eq!(symbols.trait_type_member(*member).map(|value| value.id()), Some(*member));
    }

    #[test]
    fn array_length_validity_is_deferred_without_losing_source_identity() {
        let compilation = compilation(
            r#"module app;

struct Broken<const flag: bool>
{
    zero: [bool; 0];
    non_integer: [bool; flag];
}
"#,
        );

        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let fields = symbols
            .struct_fields()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let [zero, non_integer] = fields.as_slice() else {
            panic!("test source must contain two source fields: {fields:?}");
        };

        let zero_field = zero.id();
        let non_integer_field = non_integer.id();

        let zero = resolved_query(
            &binding_context,
            SymbolQueryRequest::<bray_symbols::StructFieldTypeQuery>::new(zero_field),
        );

        let non_integer = resolved_query(
            &binding_context,
            SymbolQueryRequest::<bray_symbols::StructFieldTypeQuery>::new(non_integer_field),
        );

        assert!(zero.diagnostics().is_empty());
        assert!(non_integer.diagnostics().is_empty());

        let zero_length = array_length(zero.value());
        let non_integer_length = array_length(non_integer.value());

        assert_constant_occurrence(&compilation, zero_length, zero_field.into(), SyntaxKind::Expression, "0");

        assert_constant_occurrence(
            &compilation,
            non_integer_length,
            non_integer_field.into(),
            SyntaxKind::Expression,
            "flag",
        );

        assert_eq!(zero_length.expected_type(), non_integer_length.expected_type());
    }

    #[test]
    fn constant_argument_validity_is_deferred_while_abi_diagnostics_remain_owned() {
        let compilation = compilation(
            r#"module app;

struct Fixed<const count: usize>
{
}

struct Broken
{
    value: Fixed<true>;
}

@abi(unknown)
@abi(c)
func invalid()
{
}
"#,
        );

        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let field = source_id(symbols.struct_fields(), |symbol| symbol.origin(), |symbol| symbol.id());

        let field_type = resolved_query(
            &binding_context,
            SymbolQueryRequest::<bray_symbols::StructFieldTypeQuery>::new(field),
        );

        let argument = constant_argument(field_type.value());

        assert_constant_occurrence(&compilation, argument, field.into(), SyntaxKind::Expression, "true");

        assert!(matches!(
            argument.expected_type(),
            ConstantExpressionExpectedType::GenericParameter(_)
        ));

        assert!(field_type.diagnostics().is_empty());

        let function = source_id(symbols.functions(), |symbol| symbol.origin(), |symbol| symbol.id());

        let signature = resolved_query(
            &binding_context,
            SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(function)),
        );

        assert!(matches!(
            type_data(&compilation, signature.value().callable_type()),
            TypeData::Callable(callable) if callable.abi() == CallableAbi::Bray
        ));

        bray_testing::assert_goal_state_diagnostic_kind(
            signature.diagnostics(),
            DiagnosticKind::BindingInvalidCallableAbi,
        );

        assert_eq!(
            crate::test_support::diagnostic_kinds(signature.diagnostics()),
            [DiagnosticKind::BindingInvalidCallableAbi]
        );
    }

    #[test]
    fn recovered_source_types_publish_error_types() {
        let compilation = compilation(
            r#"module app;

struct Broken
{
    value: ;
}
"#,
        );

        let symbols = symbol_graph(&compilation);
        let cancellation = CancellationToken::new();
        let binding_context = binding_context(&compilation, &cancellation);

        let field = source_id(symbols.struct_fields(), |symbol| symbol.origin(), |symbol| symbol.id());

        let field_type = resolved_query(
            &binding_context,
            SymbolQueryRequest::<bray_symbols::StructFieldTypeQuery>::new(field),
        );

        assert!(matches!(type_data(&compilation, field_type.value()), TypeData::Error));
    }

    #[test]
    fn source_query_diagnostics_and_cancellation_remain_query_owned() {
        let invalid_compilation = compilation(
            r#"module app;

func invalid(value: MissingType)
{
}
"#,
        );

        let symbols = symbol_graph(&invalid_compilation);

        let function = source_id(symbols.functions(), |symbol| symbol.origin(), |symbol| symbol.id());

        let cancellation = CancellationToken::new();
        let invalid_binding_context = binding_context(&invalid_compilation, &cancellation);

        let request = SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(function));

        let signature = resolved_query(&invalid_binding_context, request);

        let diagnostic_kinds = crate::test_support::diagnostic_kinds(signature.diagnostics());

        assert_eq!(diagnostic_kinds, [DiagnosticKind::BindingUnresolvedName]);

        let cancelled_compilation = compilation(SOURCE);
        let cancelled_symbols = symbol_graph(&cancelled_compilation);

        let cancelled_function =
            source_id(cancelled_symbols.functions(), |symbol| symbol.origin(), |symbol| symbol.id());

        let cancellation = CancellationToken::new();

        cancellation.cancel();

        let cancelled_binding_context = binding_context(&cancelled_compilation, &cancellation);

        let request = SymbolQueryRequest::<CallableSignatureQuery>::new(CallableSymbolId::from(cancelled_function));

        assert_eq!(
            cancelled_binding_context.resolve_symbol_query(request),
            Err(BindingQueryError::Cancelled)
        );
    }

    fn array_length(template: &TypeExpressionTemplate) -> ConstantExpressionOccurrence {
        let TypeExpressionTemplate::Array { length, .. } = template else {
            panic!("array type must retain its source length occurrence");
        };

        *length
    }

    fn constant_argument(template: &TypeExpressionTemplate) -> ConstantExpressionOccurrence {
        let TypeExpressionTemplate::Named { arguments, .. } = template else {
            panic!("generic constant application must retain a named type template");
        };

        let [GenericArgumentTemplate::Constant(occurrence)] = arguments.as_ref() else {
            panic!("test generic application must retain one constant occurrence");
        };

        *occurrence
    }

    fn assert_constant_occurrence(
        compilation: &crate::Compilation,
        occurrence: ConstantExpressionOccurrence,
        owner: AnySymbolId,
        syntax_kind: SyntaxKind,
        expected_text: &str,
    ) {
        let key = occurrence.key();
        let syntax = key.syntax();

        let Some(source) = compilation.source(syntax.source_id()) else {
            panic!("constant expression source must remain loaded");
        };

        let Some(actual_text) = source.text_slice(syntax.full_text_range(source)) else {
            panic!("constant expression range must remain valid");
        };

        assert_eq!(key.owner(), owner);
        assert_eq!(syntax.syntax_kind(), syntax_kind);
        assert_eq!(actual_text, expected_text);
    }
}
