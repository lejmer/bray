use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_declarations::DeclarationTable;
use bray_diagnostics::{
    DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind,
};
use bray_symbols::{
    AnySymbolId, CallableContractTypeQuery, CallableInstanceData, CallableSignatureQuery, CallableSymbolId,
    ConstantDeclaredTypeQuery, GenericArgument, GenericArgumentTemplate, GenericConstParameterDeclaredTypeQuery,
    GenericSubstitutionId, ImplementationInstanceId, ImplementationSubjectQuery, ImplementationSymbolId,
    ImplementedTraitApplicationQuery, InherentTypeMemberValueQuery, PredicateDefinitionSymbolId,
    PredicateSignatureTemplateQuery, SemanticReference, SemanticValueStore, StructFieldTypeQuery, SymbolGraph,
    SymbolKey, SymbolOrigin, SymbolQueryContract, SymbolQueryRequest, TraitApplicationTemplate,
    TraitConstantFulfillmentDeclaredTypeQuery, TraitConstantMemberDeclaredTypeQuery, TraitTypeFulfillmentValueQuery,
    TypeData, TypeExpressionTemplate, TypeId, UnionPayloadFieldTypeQuery,
};

use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::diagnostics::source_diagnostic;
use crate::fact::FactQueryError;

pub(super) fn validate_public_surface(
    binder: &CompilationBindingContext<'_>,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
    public_symbols: &BTreeSet<AnySymbolId>,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, FactQueryError> {
    let mut is_recovered = false;

    for symbol in public_symbols {
        if belongs_to_internal_implementation(binder, *symbol, semantic_values, symbols, declarations)? {
            continue;
        }

        let exposes_internal = match *symbol {
            AnySymbolId::Constant(owner) => validate_type_template::<ConstantDeclaredTypeQuery>(
                binder,
                owner,
                semantic_values,
                symbols,
                declarations,
                diagnostics,
            )?,
            AnySymbolId::TraitConstantMember(owner) => validate_type_template::<TraitConstantMemberDeclaredTypeQuery>(
                binder,
                owner,
                semantic_values,
                symbols,
                declarations,
                diagnostics,
            )?,
            AnySymbolId::TraitConstantFulfillment(owner) => {
                validate_type_template::<TraitConstantFulfillmentDeclaredTypeQuery>(
                    binder,
                    owner,
                    semantic_values,
                    symbols,
                    declarations,
                    diagnostics,
                )?
            }
            AnySymbolId::GenericConstParameter(owner) => {
                validate_type_template::<GenericConstParameterDeclaredTypeQuery>(
                    binder,
                    owner,
                    semantic_values,
                    symbols,
                    declarations,
                    diagnostics,
                )?
            }
            AnySymbolId::StructField(owner) => validate_type_template::<StructFieldTypeQuery>(
                binder,
                owner,
                semantic_values,
                symbols,
                declarations,
                diagnostics,
            )?,
            AnySymbolId::UnionPayloadField(owner) => validate_type_template::<UnionPayloadFieldTypeQuery>(
                binder,
                owner,
                semantic_values,
                symbols,
                declarations,
                diagnostics,
            )?,
            AnySymbolId::InherentTypeMember(owner) => validate_type_template::<InherentTypeMemberValueQuery>(
                binder,
                owner,
                semantic_values,
                symbols,
                declarations,
                diagnostics,
            )?,
            AnySymbolId::TraitTypeFulfillment(owner) => validate_type_template::<TraitTypeFulfillmentValueQuery>(
                binder,
                owner,
                semantic_values,
                symbols,
                declarations,
                diagnostics,
            )?,
            AnySymbolId::CallableContract(owner) => validate_type_template::<CallableContractTypeQuery>(
                binder,
                owner,
                semantic_values,
                symbols,
                declarations,
                diagnostics,
            )?,
            _ => None,
        };

        let exposes_internal = if let Some(callable) = CallableSymbolId::try_from_any(*symbol) {
            validate_callable_signature(binder, callable, semantic_values, symbols, declarations, diagnostics)?
                .or(exposes_internal)
        } else {
            exposes_internal
        };

        let exposes_internal = if let Some(predicate) = PredicateDefinitionSymbolId::try_from_any(*symbol) {
            validate_predicate_signature(binder, predicate, semantic_values, symbols, declarations, diagnostics)?
                .or(exposes_internal)
        } else {
            exposes_internal
        };

        if let Some(internal) = exposes_internal {
            add_internal_dependency_diagnostic(*symbol, internal, symbols, diagnostics)?;

            is_recovered = true;
        }
    }

    Ok(is_recovered)
}

/// Reports whether a symbol belongs to an implementation that other packages can't reach, because it is for an internal
/// type or of a trait application that names an internal declaration.
fn belongs_to_internal_implementation(
    binder: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Result<bool, FactQueryError> {
    let implementation = std::iter::successors(Some(symbol), |symbol| symbols.containing_symbol(*symbol))
        .find_map(ImplementationSymbolId::try_from_any);

    let Some(implementation) = implementation else {
        return Ok(false);
    };

    // The checks of the header itself report its diagnostics.
    let subject = binder
        .resolve_symbol_query(SymbolQueryRequest::<ImplementationSubjectQuery>::new(implementation))
        .map_err(binding_query_error)?;

    if template_internal_dependency(subject.value().ty(), semantic_values, symbols, declarations)?.is_some() {
        return Ok(true);
    }

    let application = binder
        .resolve_symbol_query(SymbolQueryRequest::<ImplementedTraitApplicationQuery>::new(implementation))
        .map_err(binding_query_error)?;

    let Some(application) = application.value() else {
        return Ok(false);
    };

    let internal = trait_application_internal_dependency(application, semantic_values, symbols, declarations)?;

    Ok(internal.is_some())
}

fn validate_callable_signature(
    binder: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    let signature = binder
        .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
        .map_err(binding_query_error)?;

    *diagnostics = diagnostics.merged(signature.diagnostics());

    template_internal_dependency(signature.value().callable_type(), semantic_values, symbols, declarations)
}

fn validate_predicate_signature(
    binder: &CompilationBindingContext<'_>,
    predicate: PredicateDefinitionSymbolId,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    let signature = binder
        .resolve_symbol_query(SymbolQueryRequest::<PredicateSignatureTemplateQuery>::new(predicate))
        .map_err(binding_query_error)?;

    *diagnostics = diagnostics.merged(signature.diagnostics());

    for parameter in signature.value().parameters() {
        if let Some(internal) = template_internal_dependency(parameter.ty(), semantic_values, symbols, declarations)? {
            return Ok(Some(internal));
        }
    }

    Ok(None)
}

fn validate_type_template<C>(
    binder: &CompilationBindingContext<'_>,
    owner: C::Owner,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<AnySymbolId>, FactQueryError>
where
    C: SymbolQueryContract<Value = TypeExpressionTemplate>,
    for<'binding> CompilationBindingContext<'binding>:
        bray_binder::SymbolQueryErrorProvider<UpstreamError = FactQueryError> + SymbolQueryProvider<C>,
{
    let result = binder
        .resolve_symbol_query(SymbolQueryRequest::<C>::new(owner))
        .map_err(binding_query_error)?;

    *diagnostics = diagnostics.merged(result.diagnostics());

    template_internal_dependency(result.value(), semantic_values, symbols, declarations)
}

pub(super) fn add_internal_dependency_diagnostic(
    owner: AnySymbolId,
    internal: AnySymbolId,
    symbols: &SymbolGraph,
    diagnostics: &mut DiagnosticBag,
) -> Result<(), FactQueryError> {
    let Some(anchor) = symbols.declaration_syntax_anchor(owner) else {
        return Ok(());
    };

    let identity = crate::compilation::diagnostics::symbol_diagnostic_identity(symbols, None, internal)?;

    let mut diagnostic = source_diagnostic(anchor, DiagnosticKind::CheckingExportDependsOnInternalDeclaration)
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::InvalidProductConfiguration,
            anchor.span(),
        ))
        .with_arg(DiagnosticArg::interface_symbol_identity(identity))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::PublicDependencyRequired));

    if let Some(internal_anchor) = symbols.declaration_syntax_anchor(internal) {
        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::RequirementOrigin,
            internal_anchor.span(),
        ));
    }

    diagnostics.add(diagnostic);

    Ok(())
}

fn template_internal_dependency(
    template: &TypeExpressionTemplate,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    let mut pending = vec![template];

    while let Some(template) = pending.pop() {
        match template {
            TypeExpressionTemplate::Resolved(ty) => {
                if let Some(internal) = resolved_type_internal_dependency(*ty, semantic_values, symbols, declarations)?
                {
                    return Ok(Some(internal));
                }
            }
            TypeExpressionTemplate::InherentTypeMember { member, ty, .. } => {
                if source_symbol_is_not_publicly_reachable((*member).into(), declarations, symbols) {
                    return Ok(Some((*member).into()));
                }

                if let Some(internal) = resolved_type_internal_dependency(*ty, semantic_values, symbols, declarations)?
                {
                    return Ok(Some(internal));
                }
            }
            TypeExpressionTemplate::Named { definition, arguments, .. } => {
                if source_symbol_is_not_publicly_reachable(definition.into_any(), declarations, symbols) {
                    return Ok(Some(definition.into_any()));
                }

                if let Some(internal) = template_arguments_internal_dependency(
                    arguments,
                    &mut pending,
                    semantic_values,
                    symbols,
                    declarations,
                )? {
                    return Ok(Some(internal));
                }
            }
            TypeExpressionTemplate::CallableContract { definition, target, arguments, .. } => {
                if source_symbol_is_not_publicly_reachable((*definition).into(), declarations, symbols) {
                    return Ok(Some((*definition).into()));
                }

                pending.push(target);

                if let Some(internal) = template_arguments_internal_dependency(
                    arguments,
                    &mut pending,
                    semantic_values,
                    symbols,
                    declarations,
                )? {
                    return Ok(Some(internal));
                }
            }
            TypeExpressionTemplate::TypeValuedMemberProjection { subject, application, .. } => {
                if source_symbol_is_not_publicly_reachable(application.definition().into(), declarations, symbols) {
                    return Ok(Some(application.definition().into()));
                }

                pending.push(subject);

                if let Some(internal) = template_arguments_internal_dependency(
                    application.arguments(),
                    &mut pending,
                    semantic_values,
                    symbols,
                    declarations,
                )? {
                    return Ok(Some(internal));
                }
            }
            TypeExpressionTemplate::Tuple(elements) => pending.extend(elements.iter()),
            TypeExpressionTemplate::Array { element, .. }
            | TypeExpressionTemplate::FlexibleArray(element)
            | TypeExpressionTemplate::Slice(element)
            | TypeExpressionTemplate::Nullable(element) => pending.push(element),
            TypeExpressionTemplate::Borrow { target, .. } => pending.push(target),
            TypeExpressionTemplate::OwnedIndirection { storage, target } => {
                pending.push(storage);
                pending.push(target);
            }
            TypeExpressionTemplate::Callable(callable) => {
                pending.extend(callable.parameters().iter().map(|parameter| parameter.ty()));
                pending.push(callable.result());
            }
            TypeExpressionTemplate::TraitView(application) => {
                let internal =
                    trait_application_internal_dependency(application, semantic_values, symbols, declarations)?;

                if internal.is_some() {
                    return Ok(internal);
                }
            }
        }
    }

    Ok(None)
}

fn trait_application_internal_dependency(
    application: &TraitApplicationTemplate,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    if source_symbol_is_not_publicly_reachable(application.definition().into(), declarations, symbols) {
        return Ok(Some(application.definition().into()));
    }

    for argument in application.arguments() {
        let internal = match argument {
            GenericArgumentTemplate::Type(ty) => {
                template_internal_dependency(ty, semantic_values, symbols, declarations)?
            }
            GenericArgumentTemplate::Resolved(_) | GenericArgumentTemplate::Constant(_) => {
                resolved_template_argument_internal_dependency(argument, semantic_values, symbols, declarations)?
            }
        };

        if internal.is_some() {
            return Ok(internal);
        }
    }

    Ok(None)
}

fn template_arguments_internal_dependency<'a>(
    arguments: &'a [GenericArgumentTemplate],
    pending: &mut Vec<&'a TypeExpressionTemplate>,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    let mut internal = None;

    for argument in arguments {
        internal = resolved_template_argument_internal_dependency(argument, semantic_values, symbols, declarations)?;

        if internal.is_some() {
            break;
        }
    }

    if internal.is_none() {
        pending.extend(arguments.iter().filter_map(|argument| match argument {
            GenericArgumentTemplate::Type(ty) => Some(ty),
            GenericArgumentTemplate::Resolved(_) | GenericArgumentTemplate::Constant(_) => None,
        }));
    }

    Ok(internal)
}

fn resolved_template_argument_internal_dependency(
    argument: &GenericArgumentTemplate,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    let GenericArgumentTemplate::Resolved(GenericArgument::Type(ty)) = argument else {
        return Ok(None);
    };

    resolved_type_internal_dependency(*ty, semantic_values, symbols, declarations)
}

pub(super) fn resolved_type_internal_dependency(
    ty: TypeId,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    Ok(semantic_value_internal_dependency(
        SemanticReference::Type(ty),
        semantic_values,
        symbols,
        declarations,
    ))
}

pub(super) fn substitution_internal_dependency(
    substitution: GenericSubstitutionId,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    Ok(semantic_value_internal_dependency(
        SemanticReference::Substitution(substitution),
        semantic_values,
        symbols,
        declarations,
    ))
}

pub(super) fn callable_instance_internal_dependency(
    instance: CallableInstanceData,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    if source_symbol_is_not_publicly_reachable(instance.definition().symbol(), declarations, symbols) {
        Ok(Some(instance.definition().symbol()))
    } else {
        substitution_internal_dependency(instance.substitution(), semantic_values, symbols, declarations)
    }
}

pub(super) fn implementation_instance_internal_dependency(
    instance: ImplementationInstanceId,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Result<Option<AnySymbolId>, FactQueryError> {
    Ok(semantic_value_internal_dependency(
        SemanticReference::ImplementationInstance(instance),
        semantic_values,
        symbols,
        declarations,
    ))
}

fn semantic_value_internal_dependency(
    root: SemanticReference,
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    declarations: &DeclarationTable,
) -> Option<AnySymbolId> {
    let mut pending = vec![root];
    let mut visited = BTreeSet::new();

    while let Some(reference) = pending.pop() {
        if !visited.insert(reference.clone()) {
            continue;
        }

        let mut internal = None;

        if let SemanticReference::Type(ty) = reference {
            assert!(
                !matches!(semantic_values.type_data(ty), TypeData::ExactInteger { .. }),
                "internal exact integer cannot enter a public declaration surface"
            );
        }

        semantic_values.written_references(reference, |reference| match reference {
            SemanticReference::Symbol(symbol) => {
                if internal.is_none() && source_symbol_is_not_publicly_reachable(symbol, declarations, symbols) {
                    internal = Some(symbol);
                }
            }
            reference => pending.push(reference),
        });

        if internal.is_some() {
            return internal;
        }
    }

    None
}

pub(in crate::compilation) fn symbol_is_publicly_reachable(
    declarations: &DeclarationTable,
    symbols: &SymbolGraph,
    mut symbol: AnySymbolId,
) -> bool {
    loop {
        if symbols
            .symbol_key(symbol)
            .and_then(SymbolKey::source_declaration_id)
            .and_then(|declaration| declarations.declaration(declaration))
            .is_some_and(|declaration| declaration.surface().is_internal())
        {
            return false;
        }

        if let AnySymbolId::Module(module) = symbol {
            return symbols
                .module(module)
                .is_some_and(|module| module.origin() == SymbolOrigin::Source && module.visibility().is_public());
        }

        let Some(owner) = symbols.containing_symbol(symbol) else {
            return false;
        };

        symbol = owner;
    }
}

pub(super) fn source_symbol_is_not_publicly_reachable(
    symbol: AnySymbolId,
    declarations: &DeclarationTable,
    symbols: &SymbolGraph,
) -> bool {
    symbols.symbol_key(symbol).and_then(SymbolKey::source_declaration_id).is_some()
        && !symbol_is_publicly_reachable(declarations, symbols, symbol)
}
