//! Which declarations return `T` where the trait member that they stand for returns `T?`.

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnySymbolId, CallableSignatureQuery, CallableSymbolId, GenericSubstitutionId, ImplementationCoherenceQuery,
    ImplementationSymbolId, SymbolQueryRequest, TypeData, TypeExpressionTemplate,
};

use super::fulfillment::{
    TypeValuedMemberResolution, fulfilled_callable, fulfilled_type, implementation_fulfillments,
    selected_type_fulfillment,
};
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::trait_refinement::{refined_trait_application, refined_trait_member};
use crate::fact::FactQueryError;

/// Whether `callable` declares the result `T` where the trait member it stands for returns `T?`. The callable is a
/// trait implementation member or a member that a refinement restates.
///
/// Such a callable returns the trait member's `T?` at runtime, so calls through the trait member and through the
/// implementation share one function. Its body produces the present state, and a call that expects `T` reads it.
pub(in crate::compilation) fn presents_optional_trait_result(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
) -> Result<bool, FactQueryError> {
    let owner = context.containing_symbol(callable.into_any()).map_err(binding_query_error)?;

    let (member, implementation, application) = match (callable, owner) {
        (CallableSymbolId::TraitFulfillment(fulfillment), Some(owner)) => {
            let implementation = ImplementationSymbolId::try_from_any(owner)
                .expect("a trait implementation member belongs to an implementation");

            let coherence = context
                .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))
                .map_err(binding_query_error)?;

            (
                fulfilled_callable(context, fulfillment)?,
                Some(implementation),
                coherence.value().trait_application(),
            )
        }
        (CallableSymbolId::TraitMember(member), Some(AnySymbolId::Trait(refinement))) => {
            let refined = refined_trait_member(context, member)?;

            (
                (refined != member).then_some(refined),
                None,
                refined_trait_application(context, refinement).map_err(binding_query_error)?,
            )
        }
        _ => return Ok(false),
    };

    let (Some(member), Some(application)) = (member, application) else {
        return Ok(false);
    };

    let arguments = context.semantic_values().trait_application_data(application).substitution();
    let required = result_optionality(context, member.into(), Some(arguments), implementation)?;
    let provided = result_optionality(context, callable, None, implementation)?;

    Ok(required > provided)
}

/// Returns how many times the result of a callable is optional: none for `T`, one for `T?` and two for `T??`. What `T`
/// is counts too: the `arguments` stand for the generic parameters around the callable, and the `implementation` gives
/// the type members of its trait their types.
pub(in crate::compilation) fn result_optionality(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
    arguments: Option<GenericSubstitutionId>,
    implementation: Option<ImplementationSymbolId>,
) -> Result<usize, FactQueryError> {
    let values = context.semantic_values();

    let signature = context
        .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
        .map_err(binding_query_error)?;

    let mut result = signature.value().result();
    let mut optionality = 0;

    while let TypeExpressionTemplate::Nullable(present) = result {
        result = present;
        optionality += 1;
    }

    let TypeExpressionTemplate::Resolved(ty) = result else {
        return Ok(optionality);
    };

    let mut ty = match arguments {
        Some(arguments) => values
            .substitute_type(*ty, arguments)
            .map_err(FactQueryError::SemanticValueStore)?,
        None => *ty,
    };

    // The type of one member can name another. A cycle has an error of its own.
    let mut followed = Vec::new();

    loop {
        while let TypeData::Nullable(present) = values.type_data(ty) {
            ty = *present;
            optionality += 1;
        }

        let (Some(implementation), TypeData::TypeValuedMemberProjection { subject, member, .. }) =
            (implementation, values.type_data(ty))
        else {
            return Ok(optionality);
        };

        // The type member of another type has nothing to do with this implementation.
        if !matches!(values.type_data(*subject), TypeData::ContextualSelf(_)) || followed.contains(member) {
            return Ok(optionality);
        }

        followed.push(*member);

        let types = implementation_fulfillments(context, implementation)?.types;

        let Some(fulfillment) = selected_type_fulfillment(context, types, *member)? else {
            return Ok(optionality);
        };

        // The check of the implementation reports what is wrong with the type.
        let TypeValuedMemberResolution::Resolved(bound) =
            fulfilled_type(context, fulfillment, &mut DiagnosticBag::new())?
        else {
            return Ok(optionality);
        };

        ty = bound;
    }
}
