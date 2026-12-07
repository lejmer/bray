use std::collections::BTreeMap;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CallableSymbolId, ConstantTermData, GenericArgument, GenericConstParameterDeclaredTypeQuery,
    GenericConstraintsQuery, GenericDeclarationTemplateQuery, GenericOwnerId, GenericParameterSymbolId,
    GenericSubstitutionData, GenericSubstitutionId, PredicateDefinitionSymbolId, PredicateSignatureTemplateQuery,
    SymbolQueryRequest, TraitApplicationId, TraitMemberFulfillmentId, TraitMemberRequirementId,
    TraitTypeFulfillmentValueQuery, TypeData, TypeExpressionTemplate,
};

use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::fact::FactQueryError;

use super::callable::callable_is_compatible;
use super::constraint::constraints_are_compatible;
use super::mismatch::{GenericParameterCategory, GenericSurfaceMismatch, TraitFulfillmentMismatch};
use super::types::type_templates_are_compatible;

macro_rules! resolve_query {
    ($binding_context:expr, $diagnostics:expr, $contract:ty, $owner:expr) => {{
        let result = $binding_context
            .resolve_symbol_query(SymbolQueryRequest::<$contract>::new($owner))
            .map_err(binding_query_error)?;

        *$diagnostics = $diagnostics.merged(result.diagnostics());

        result
    }};
}

pub(super) use resolve_query;

pub(in crate::compilation::implementation::conformance) struct CompatibilityContext<'binding_context, 'compilation> {
    pub(super) symbols: &'binding_context bray_symbols::SymbolGraph,
    pub(super) imported: Option<&'binding_context bray_symbols::ImportedSymbolSkeleton>,
    pub(super) values: &'binding_context bray_symbols::SemanticValueStore,
    pub(super) binding_context: &'binding_context CompilationBindingContext<'compilation>,
    pub(super) subject: bray_symbols::TypeId,
    pub(super) trait_application: TraitApplicationId,
    pub(super) type_bindings: &'binding_context BTreeMap<bray_symbols::TraitTypeMemberSymbolId, TypeExpressionTemplate>,
}

impl<'binding_context, 'compilation> CompatibilityContext<'binding_context, 'compilation> {
    pub(in crate::compilation::implementation::conformance) fn new(
        symbols: &'binding_context bray_symbols::SymbolGraph,
        imported: Option<&'binding_context bray_symbols::ImportedSymbolSkeleton>,
        values: &'binding_context bray_symbols::SemanticValueStore,
        binding_context: &'binding_context CompilationBindingContext<'compilation>,
        subject: bray_symbols::TypeId,
        trait_application: TraitApplicationId,
        type_bindings: &'binding_context BTreeMap<bray_symbols::TraitTypeMemberSymbolId, TypeExpressionTemplate>,
    ) -> Self {
        Self {
            symbols,
            imported,
            values,
            binding_context,
            subject,
            trait_application,
            type_bindings,
        }
    }
}

pub(in crate::compilation::implementation::conformance) fn fulfillment_is_compatible(
    context: &CompatibilityContext<'_, '_>,
    requirement: TraitMemberRequirementId,
    fulfillment: TraitMemberFulfillmentId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<TraitFulfillmentMismatch>, FactQueryError> {
    let values = context.values;
    let binding_context = context.binding_context;
    let trait_application = context.trait_application;
    let type_bindings = context.type_bindings;

    match (requirement, fulfillment) {
        (TraitMemberRequirementId::Callable(requirement), TraitMemberFulfillmentId::Callable(fulfillment)) => {
            callable_is_compatible(context, requirement.into(), fulfillment.into(), diagnostics)
        }
        (TraitMemberRequirementId::Constant(requirement), TraitMemberFulfillmentId::Constant(fulfillment)) => {
            let fulfillment_context = fulfillment_self_context(binding_context, fulfillment.into())?;

            let requirement = resolve_query!(
                binding_context,
                diagnostics,
                bray_symbols::TraitConstantMemberDeclaredTypeQuery,
                requirement
            );

            let fulfillment = resolve_query!(
                binding_context,
                diagnostics,
                bray_symbols::TraitConstantFulfillmentDeclaredTypeQuery,
                fulfillment
            );

            let compatible = type_templates_are_compatible(
                values,
                context.subject,
                trait_application,
                fulfillment_context,
                None,
                requirement.value(),
                fulfillment.value(),
                type_bindings,
            )?;

            Ok((!compatible).then(|| TraitFulfillmentMismatch::ConstantType {
                required: requirement.value().clone(),
                provided: fulfillment.value().clone(),
            }))
        }
        (TraitMemberRequirementId::Type(_), TraitMemberFulfillmentId::Type(fulfillment)) => {
            let value = resolve_query!(binding_context, diagnostics, TraitTypeFulfillmentValueQuery, fulfillment);

            Ok((value.value().resolved_type().is_none() && value.diagnostics().has_errors())
                .then_some(TraitFulfillmentMismatch::TypeValueUnavailable))
        }
        (TraitMemberRequirementId::Predicate(requirement), TraitMemberFulfillmentId::Predicate(fulfillment)) => {
            predicate_is_compatible(context, requirement.into(), fulfillment.into(), diagnostics)
        }
        (TraitMemberRequirementId::Finalizer(requirement), TraitMemberFulfillmentId::Finalizer(fulfillment)) => {
            callable_is_compatible(context, requirement.into(), fulfillment.into(), diagnostics)
        }
        (TraitMemberRequirementId::Destructor(requirement), TraitMemberFulfillmentId::Destructor(fulfillment)) => {
            callable_is_compatible(context, requirement.into(), fulfillment.into(), diagnostics)
        }
        (TraitMemberRequirementId::ScopeEnter(requirement), TraitMemberFulfillmentId::ScopeEnter(fulfillment)) => {
            callable_is_compatible(context, requirement.into(), fulfillment.into(), diagnostics)
        }
        (TraitMemberRequirementId::ScopeExit(requirement), TraitMemberFulfillmentId::ScopeExit(fulfillment)) => {
            callable_is_compatible(context, requirement.into(), fulfillment.into(), diagnostics)
        }
        _ => Ok(Some(TraitFulfillmentMismatch::MemberCategory)),
    }
}

pub(in crate::compilation::implementation::conformance) fn subject_lifecycle_is_compatible(
    context: &CompatibilityContext<'_, '_>,
    requirement: TraitMemberRequirementId,
    fulfillment: CallableSymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<TraitFulfillmentMismatch>, FactQueryError> {
    let requirement = match requirement {
        TraitMemberRequirementId::Finalizer(requirement) => requirement.into(),
        TraitMemberRequirementId::Destructor(requirement) => requirement.into(),
        _ => return Ok(Some(TraitFulfillmentMismatch::MemberCategory)),
    };

    callable_is_compatible(context, requirement, fulfillment, diagnostics)
}

#[expect(
    clippy::too_many_arguments,
    reason = "generic conformance joins subject, trait application, requirement and fulfillment identities, and type bindings"
)]
pub(super) fn generic_surfaces_are_compatible(
    values: &bray_symbols::SemanticValueStore,
    subject: bray_symbols::TypeId,
    binding_context: &CompilationBindingContext<'_>,
    trait_application: TraitApplicationId,
    requirement: bray_symbols::AnySymbolId,
    fulfillment: bray_symbols::AnySymbolId,
    type_bindings: &BTreeMap<bray_symbols::TraitTypeMemberSymbolId, TypeExpressionTemplate>,
    diagnostics: &mut DiagnosticBag,
) -> Result<(Option<GenericSurfaceMismatch>, Option<GenericSubstitutionId>), FactQueryError> {
    let fulfillment_context = fulfillment_self_context(binding_context, fulfillment)?;

    let Some(requirement_owner) = GenericOwnerId::try_new(requirement) else {
        return Ok((None, None));
    };

    let Some(fulfillment_owner) = GenericOwnerId::try_new(fulfillment) else {
        return Ok((Some(GenericSurfaceMismatch::FulfillmentIsNotGeneric), None));
    };

    let requirement = resolve_query!(binding_context, diagnostics, GenericDeclarationTemplateQuery, requirement_owner);

    let fulfillment = resolve_query!(binding_context, diagnostics, GenericDeclarationTemplateQuery, fulfillment_owner);

    if requirement.value().parameters().len() != fulfillment.value().parameters().len() {
        return Ok((
            Some(GenericSurfaceMismatch::ParameterCount {
                required: requirement.value().parameters().len(),
                provided: fulfillment.value().parameters().len(),
            }),
            None,
        ));
    }

    let mut arguments = Vec::with_capacity(fulfillment.value().parameters().len());

    for (ordinal, (requirement_parameter, fulfillment_parameter)) in requirement
        .value()
        .parameters()
        .iter()
        .zip(fulfillment.value().parameters())
        .enumerate()
    {
        match (requirement_parameter, fulfillment_parameter) {
            (GenericParameterSymbolId::Type(_), GenericParameterSymbolId::Type(fulfillment)) => {
                let ty = values
                    .intern_type(TypeData::TypeParameter(*fulfillment))
                    .map_err(FactQueryError::SemanticValueStore)?;

                arguments.push(GenericArgument::Type(ty));
            }
            (GenericParameterSymbolId::Const(_), GenericParameterSymbolId::Const(fulfillment)) => {
                let term = values
                    .intern_constant_term(ConstantTermData::Parameter(*fulfillment))
                    .map_err(FactQueryError::SemanticValueStore)?;

                arguments.push(GenericArgument::Constant(term));
            }
            (requirement, fulfillment) => {
                let category = |parameter: &GenericParameterSymbolId| match parameter {
                    GenericParameterSymbolId::Type(_) => GenericParameterCategory::Type,
                    GenericParameterSymbolId::Const(_) => GenericParameterCategory::Constant,
                };

                return Ok((
                    Some(GenericSurfaceMismatch::ParameterCategory {
                        ordinal,
                        required: category(requirement),
                        provided: category(fulfillment),
                    }),
                    None,
                ));
            }
        }
    }

    let substitution = GenericSubstitutionData::try_new(
        requirement_owner,
        requirement.value().parameters().iter().copied(),
        arguments,
    )
    .map_err(|cause| crate::compilation::SemanticQueryFailure::GenericSubstitution {
        owner: Some(requirement_owner),
        cause,
    })?;

    let substitution = values
        .intern_generic_substitution(substitution)
        .map_err(FactQueryError::SemanticValueStore)?;

    for (ordinal, (requirement, fulfillment)) in requirement
        .value()
        .parameters()
        .iter()
        .zip(fulfillment.value().parameters())
        .enumerate()
    {
        let (GenericParameterSymbolId::Const(requirement), GenericParameterSymbolId::Const(fulfillment)) =
            (requirement, fulfillment)
        else {
            continue;
        };

        let requirement_type = resolve_query!(
            binding_context,
            diagnostics,
            GenericConstParameterDeclaredTypeQuery,
            *requirement
        );

        let fulfillment_type = resolve_query!(
            binding_context,
            diagnostics,
            GenericConstParameterDeclaredTypeQuery,
            *fulfillment
        );

        if !type_templates_are_compatible(
            values,
            subject,
            trait_application,
            fulfillment_context,
            Some(substitution),
            requirement_type.value(),
            fulfillment_type.value(),
            type_bindings,
        )? {
            return Ok((
                Some(GenericSurfaceMismatch::ConstantParameterType {
                    ordinal,
                    required: requirement_type.value().clone(),
                    provided: fulfillment_type.value().clone(),
                }),
                None,
            ));
        }
    }

    let requirement_constraints =
        resolve_query!(binding_context, diagnostics, GenericConstraintsQuery, requirement_owner);

    let fulfillment_constraints =
        resolve_query!(binding_context, diagnostics, GenericConstraintsQuery, fulfillment_owner);

    if let Some(mismatch) = constraints_are_compatible(
        values,
        subject,
        trait_application,
        substitution,
        requirement_constraints.value(),
        fulfillment_constraints.value(),
    )? {
        return Ok((Some(GenericSurfaceMismatch::Constraints(mismatch)), None));
    }

    Ok((None, Some(substitution)))
}

fn predicate_is_compatible(
    context: &CompatibilityContext<'_, '_>,
    requirement: PredicateDefinitionSymbolId,
    fulfillment: PredicateDefinitionSymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<TraitFulfillmentMismatch>, FactQueryError> {
    let symbols = context.symbols;
    let imported = context.imported;
    let values = context.values;
    let binding_context = context.binding_context;
    let trait_application = context.trait_application;
    let type_bindings = context.type_bindings;
    let fulfillment_context = fulfillment_self_context(binding_context, fulfillment.into_any())?;

    let requirement_signature =
        resolve_query!(binding_context, diagnostics, PredicateSignatureTemplateQuery, requirement);

    let fulfillment_signature =
        resolve_query!(binding_context, diagnostics, PredicateSignatureTemplateQuery, fulfillment);

    let (generic_mismatch, generic_substitution) = generic_surfaces_are_compatible(
        values,
        context.subject,
        binding_context,
        trait_application,
        requirement.into_any(),
        fulfillment.into_any(),
        type_bindings,
        diagnostics,
    )?;

    if let Some(mismatch) = generic_mismatch {
        return Ok(Some(TraitFulfillmentMismatch::Generic(mismatch)));
    }

    if requirement_signature.value().is_trusted() != fulfillment_signature.value().is_trusted() {
        return Ok(Some(TraitFulfillmentMismatch::PredicateTrust {
            required: requirement_signature.value().is_trusted(),
            provided: fulfillment_signature.value().is_trusted(),
        }));
    }

    if requirement_signature.value().parameters().len() != fulfillment_signature.value().parameters().len() {
        return Ok(Some(TraitFulfillmentMismatch::PredicateParameterCount {
            required: requirement_signature.value().parameters().len(),
            provided: fulfillment_signature.value().parameters().len(),
        }));
    }

    for (ordinal, (requirement, fulfillment)) in requirement_signature
        .value()
        .parameters()
        .iter()
        .zip(fulfillment_signature.value().parameters())
        .enumerate()
    {
        let requirement_name = symbols
            .member_name(requirement.parameter().into())
            .or_else(|| imported.and_then(|symbols| symbols.member_name(requirement.parameter().into())))
            .ok_or_else(|| {
                crate::compilation::SemanticQueryFailure::contract(
                    crate::compilation::SemanticQueryContext::Symbol(requirement.parameter().into()),
                    crate::compilation::SemanticQueryViolation::Missing(
                        crate::compilation::SemanticDataKind::MemberName,
                    ),
                )
            })?;

        let fulfillment_name = symbols
            .member_name(fulfillment.parameter().into())
            .or_else(|| imported.and_then(|symbols| symbols.member_name(fulfillment.parameter().into())))
            .ok_or_else(|| {
                crate::compilation::SemanticQueryFailure::contract(
                    crate::compilation::SemanticQueryContext::Symbol(fulfillment.parameter().into()),
                    crate::compilation::SemanticQueryViolation::Missing(
                        crate::compilation::SemanticDataKind::MemberName,
                    ),
                )
            })?;

        if requirement_name != fulfillment_name {
            return Ok(Some(TraitFulfillmentMismatch::PredicateParameterName {
                ordinal,
                required: bray_diagnostics::DiagnosticName::of(requirement_name),
                provided: bray_diagnostics::DiagnosticName::of(fulfillment_name),
            }));
        }

        if !type_templates_are_compatible(
            values,
            context.subject,
            trait_application,
            fulfillment_context,
            generic_substitution,
            requirement.ty(),
            fulfillment.ty(),
            type_bindings,
        )? {
            return Ok(Some(TraitFulfillmentMismatch::PredicateParameterType {
                ordinal,
                required: requirement.ty().clone(),
                provided: fulfillment.ty().clone(),
            }));
        }
    }

    Ok(None)
}

pub(super) fn fulfillment_self_context(
    binding_context: &CompilationBindingContext<'_>,
    fulfillment: bray_symbols::AnySymbolId,
) -> Result<Option<bray_symbols::SelfTypeContext>, FactQueryError> {
    binding_context
        .containing_symbol(fulfillment)
        .map(|owner| owner.and_then(bray_symbols::SelfTypeContext::try_new))
        .map_err(binding_query_error)
}
